import { spawn, execFileSync, type ChildProcess } from 'node:child_process';
import { once } from 'node:events';
import fs from 'node:fs';
import net from 'node:net';
import path from 'node:path';

import { releaseOnExit } from './cleanup.ts';

/** A built core and the built frontend it serves. */
export type Build = { core: string; frontend: string };
/** CPU is null where there is no /proc to read it from. */
export type Usage = { coreCpuMs: number | null; toolCpuMs: number | null; ffmpeg: number; ffprobe: number };

const START_MS = 60_000;
const STOP_MS = 30_000;

async function freePort() {
  const server = net.createServer().listen(0, '127.0.0.1');
  await once(server, 'listening');
  const { port } = server.address() as net.AddressInfo;
  server.close();
  await once(server, 'close');
  return port;
}

/** Puts an `ffmpeg` and an `ffprobe` that log each start before the real ones. The core needs no change, so any commit can be measured. */
function countTools(directory: string) {
  const tools = path.join(directory, 'tools');
  const log = path.join(directory, 'tools.log');
  fs.mkdirSync(tools, { recursive: true });
  fs.writeFileSync(log, '');
  for (const tool of ['ffmpeg', 'ffprobe']) {
    const real = execFileSync('sh', ['-c', `command -v ${tool}`], { encoding: 'utf8' }).trim();
    fs.writeFileSync(path.join(tools, tool), `#!/bin/sh\necho ${tool} >> "$SCENARIO_TOOL_LOG"\nexec "${real}" "$@"\n`, { mode: 0o755 });
  }
  return { log, env: { ...process.env, PATH: `${tools}${path.delimiter}${process.env.PATH}`, SCENARIO_TOOL_LOG: log } };
}

/** The fields of /proc/<pid>/stat after the name, which may itself contain spaces. */
const stat = (pid: number) => fs.readFileSync(`/proc/${pid}/stat`, 'utf8').replace(/^.*\) /s, '').split(' ');

/** samply starts the core itself, so the core is its child. */
function childRunning(parent: number, executable: string) {
  for (const entry of fs.readdirSync('/proc')) {
    if (!/^\d+$/.test(entry)) continue;
    try {
      if (fs.readlinkSync(`/proc/${entry}/exe`) === executable && Number(stat(Number(entry))[1]) === parent) return Number(entry);
    } catch (error) {
      // Another user's process, or one that ended while the list was read.
      if (!['EACCES', 'ENOENT', 'EPERM', 'ESRCH'].includes((error as NodeJS.ErrnoException).code ?? '')) throw error;
    }
  }
  throw new Error(`${executable} is not running under process ${parent}`);
}

function exited(child: ChildProcess) {
  return child.exitCode !== null || child.signalCode !== null;
}

export class Core {
  readonly origin: string;
  /** Where the core writes the thumbnails. */
  readonly thumbnails: string;
  private readonly child: ChildProcess;
  private readonly executable: string;
  private readonly toolLog: string;
  private readonly recorded: boolean;
  private readonly logFile: string;
  private readonly forget: () => void;

  private constructor(origin: string, directory: string, child: ChildProcess, executable: string, toolLog: string, recorded: boolean, logFile: string) {
    this.origin = origin;
    this.thumbnails = path.join(directory, 'data', 'thumbnails');
    this.child = child;
    this.executable = executable;
    this.toolLog = toolLog;
    this.recorded = recorded;
    this.logFile = logFile;
    this.forget = releaseOnExit(() => {
      if (!exited(child)) this.signal('SIGKILL');
    });
  }

  /** Starts the core on `directory`/library and waits for its first answer. With `profile`, samply records it to that file. */
  static async start(build: Build, directory: string, profile?: string) {
    const executable = fs.realpathSync(build.core);
    const port = await freePort();
    const { log, env } = countTools(directory);
    const command = [executable, path.join(directory, 'data'), path.join(directory, 'library'), build.frontend, String(port)];
    if (profile) command.unshift('samply', 'record', '--save-only', '-o', profile, '--');
    const logFile = path.join(directory, 'core.log');
    const output = fs.openSync(logFile, 'a');
    const child = spawn(command[0], command.slice(1), { env, stdio: ['ignore', output, output] });
    fs.closeSync(output);
    let failure: Error | undefined;
    child.on('error', (error) => { failure = error; });
    const core = new Core(`http://127.0.0.1:${port}`, directory, child, executable, log, profile !== undefined, logFile);
    try {
      await until('the core to answer', START_MS, async () => {
        if (failure) throw failure;
        if (exited(child)) throw new Error(`the core stopped while starting:\n${core.logTail()}`);
        try {
          return (await fetch(`${core.origin}/health`)).ok;
        } catch (error) {
          // Refused until the core listens.
          if (error instanceof TypeError) return false;
          throw error;
        }
      });
    } catch (error) {
      if (failure) core.forget();
      else await core.stop();
      throw error;
    }
    return core;
  }

  /** Throws when the core has stopped by itself. */
  check() {
    if (exited(this.child)) throw new Error('the core stopped by itself');
  }

  logTail() {
    return fs.readFileSync(this.logFile, 'utf8').split('\n').slice(-15).join('\n');
  }

  async json<T>(url: string, init?: RequestInit) {
    const response = await fetch(`${this.origin}${url}`, init);
    if (!response.ok) throw new Error(`${url} answered HTTP ${response.status}: ${await response.text()}`);
    return await response.json() as T;
  }

  /** What the core and the tools it started have used since it started. A tool's CPU counts once it has ended. */
  usage(): Usage {
    const started = fs.readFileSync(this.toolLog, 'utf8').split('\n');
    const count = (tool: string) => started.filter((line) => line === tool).length;
    const tools = { ffmpeg: count('ffmpeg'), ffprobe: count('ffprobe') };
    if (!fs.existsSync('/proc/self/stat')) return { coreCpuMs: null, toolCpuMs: null, ...tools };
    const fields = stat(this.pid());
    // utime, stime, cutime and cstime, in the 100 ticks per second Linux reports to every program.
    const [user, system, childUser, childSystem] = fields.slice(11, 15).map((ticks) => Number(ticks) * 10);
    return { coreCpuMs: user + system, toolCpuMs: childUser + childSystem, ...tools };
  }

  private pid() {
    const { pid } = this.child;
    if (pid === undefined) throw new Error('the core did not start');
    return this.recorded ? childRunning(pid, this.executable) : pid;
  }

  /** Signals the core itself, not samply, which saves the profile and ends once the core has. */
  private signal(name: NodeJS.Signals) {
    try {
      process.kill(this.pid(), name);
    } catch (error) {
      console.error(`Could not send ${name} to the core: ${String(error)}`);
      if (name === 'SIGKILL') this.child.kill(name);
    }
  }

  async stop() {
    let killed = false;
    if (!exited(this.child)) {
      const stopped = once(this.child, 'exit');
      this.signal('SIGINT');
      // Repeated, because samply can be left after the core is killed.
      const timer = setInterval(() => {
        killed = true;
        this.signal('SIGKILL');
      }, this.recorded ? STOP_MS * 4 : STOP_MS);
      await stopped;
      clearInterval(timer);
    }
    this.forget();
    if (killed) throw new Error('the core did not stop and was killed');
  }
}

export async function until(what: string, timeoutMs: number, ready: () => Promise<boolean>) {
  const end = Date.now() + timeoutMs;
  while (!(await ready())) {
    if (Date.now() > end) throw new Error(`waited ${timeoutMs / 1000} s for ${what}`);
    // The core has no event to wait for, so it is asked again.
    await new Promise((resolve) => setTimeout(resolve, 100));
  }
}
