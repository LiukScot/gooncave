const resolveApiBase = () => {
  const envBase = import.meta.env.VITE_API_BASE_URL;
  if (envBase && envBase.length > 0) return envBase;
  // Same-origin in dev: the Vite proxy forwards /api to the backend, so the
  // app works from localhost and from a LAN address alike without CORS or a
  // cookie scoped to the wrong host.
  if (import.meta.env.DEV) return '/api';
  if (typeof window !== 'undefined') return window.location.origin;
  return 'http://localhost:4100';
};

export const API_BASE = resolveApiBase();

export const apiFetch = (input: RequestInfo | URL, init?: RequestInit) => {
  return fetch(input, {
    ...init,
    credentials: 'include'
  });
};

export const jsonHeaders = { 'Content-Type': 'application/json' };

export const extractErrorMessage = (text: string, fallback: string) => {
  let message = text || fallback;
  if (text) {
    try {
      const parsed = JSON.parse(text) as {
        error?: string;
        message?: string;
        statusCode?: number;
        issues?: Array<{ message?: string }>;
      };
      const firstIssue = parsed?.issues?.find(
        (issue) => issue?.message
      )?.message;
      // Fastify's own body for a thrown error: `error` is only the status
      // text ("Internal Server Error") and the reason sits in `message`.
      const thrownMessage =
        parsed?.statusCode !== undefined ? parsed.message : undefined;
      const parsedMessage = firstIssue || thrownMessage || parsed?.error;
      if (parsedMessage) {
        message = parsedMessage;
      }
    } catch (err) {
      // Non-JSON body (plain text, HTML, empty) is the common case for
      // proxy/gateway errors, so we keep the raw text we already have in
      // `message`. Surface the parse failure on the console so a malformed
      // JSON response from our own backend doesn't disappear silently.

      console.debug('extractErrorMessage: response body was not JSON', err);
    }
  }
  return message;
};

/** The machine-readable `code` of a thrown backend error, when it has one. */
const extractErrorCode = (text: string): string | undefined => {
  try {
    const code = (JSON.parse(text) as { code?: unknown } | null)?.code;
    return typeof code === 'string' ? code : undefined;
  } catch {
    return undefined;
  }
};

export const handle = async <T>(res: Response): Promise<T> => {
  if (!res.ok) {
    const text = await res.text();
    const message = extractErrorMessage(text, res.statusText);
    const error = new Error(message) as Error & {
      status?: number;
      code?: string;
    };
    error.status = res.status;
    error.code = extractErrorCode(text);
    throw error;
  }
  return res.json() as Promise<T>;
};
