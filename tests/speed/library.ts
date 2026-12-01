import path from 'node:path';

export const quote = (value: string) => "'" + value.replaceAll("'", "'\\''") + "'";

const LANDSCAPE = 180;
const PORTRAIT = 70;
/** The pictures and the clip that `seedLibrary` makes. */
export const LIBRARY_FILES = LANDSCAPE + PORTRAIT + 1;

/** The shell command that makes the library. */
export function seedLibrary(library: string) {
  const output = (name: string) => quote(path.join(library, name));
  // More than one gallery page. Each frame of testsrc2 differs, so the pictures do not collapse into duplicate stacks.
  return [
    `mkdir -p ${quote(library)}`,
    `ffmpeg -v error -f lavfi -i testsrc2=size=640x480:rate=1 -frames:v ${LANDSCAPE} ${output('landscape-%03d.jpg')}`,
    `ffmpeg -v error -f lavfi -i testsrc2=size=480x640:rate=1 -frames:v ${PORTRAIT} ${output('portrait-%03d.jpg')}`,
    `ffmpeg -v error -f lavfi -i testsrc=size=320x240:rate=10 -t 2 -c:v libvpx-vp9 -cpu-used 8 ${output('clip.mp4')}`
  ].join(' && ');
}
