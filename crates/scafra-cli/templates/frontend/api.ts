/**
 * A client for {{NAME}}.
 *
 * Written by `scafra openapi client`. Write it again when the API has changed,
 * and not here.
 */

/**
 * One page of a list. It knows if there is more, but not the total, which is
 * slow to count in a large table.
 */
export interface Slice {
  /** Whether there is a page after this one. */
  hasNext: boolean;
  /** The rows. */
  items: Array<Task>;
  /** The number of the page, counted from 0. */
  page: number;
  /** How many rows a page has. */
  size: number;
}

export interface Task {
  done: boolean;
  id: number;
  title: string;
}

/** What a client sends to add or change a task. */
export interface TaskInput {
  done?: boolean;
  title: string;
}

export interface ListQuery {
  page?: number;
  size?: number;
}

export interface ClientOptions {
  /** Where the API is. The same place as the page without it. */
  baseUrl?: string | undefined;
  /** Headers for every call, such as `Authorization`. */
  headers?: HeadersInit | (() => HeadersInit | Promise<HeadersInit>) | undefined;
  /** Another `fetch`, for tests. */
  fetch?: typeof fetch | undefined;
}

/** Every answer that is not a success. */
export class ApiError extends Error {
  readonly status: number;
  /** Such as `validation_failed`. It does not change. */
  readonly code: string | undefined;
  /** What the server said, as JSON if it is that. */
  readonly body: unknown;

  constructor(status: number, body: unknown) {
    const problem = (typeof body === "object" && body !== null ? body : {}) as {
      code?: string;
      detail?: string;
      title?: string;
    };
    super(problem.detail ?? problem.title ?? `The server answered with status ${status}`);
    this.name = "ApiError";
    this.status = status;
    this.code = problem.code;
    this.body = body;
  }
}

interface Call {
  init?: RequestInit | undefined;
  query?: object | undefined;
  headers?: object | undefined;
  json?: unknown | undefined;
  form?: object | undefined;
  text?: string | undefined;
  raw?: BodyInit | undefined;
}

const part = (value: unknown): string => encodeURIComponent(String(value));

/** Values that are not there are not sent. */
function given(values: object | undefined): Array<[string, string]> {
  return Object.entries(values ?? {})
    .filter(([, value]) => value !== undefined && value !== null)
    .map(([name, value]) => [name, String(value)]);
}

export type Client = ReturnType<typeof createClient>;

export function createClient(options: ClientOptions = {}) {
  const base = (options.baseUrl ?? "").replace(/\/+$/, "");
  const send = options.fetch ?? fetch;

  async function call(method: string, path: string, read: "json", request: Call): Promise<any>;
  async function call(method: string, path: string, read: "text", request: Call): Promise<string>;
  async function call(method: string, path: string, read: "raw", request: Call): Promise<Response>;
  async function call(method: string, path: string, read: "nothing", request: Call): Promise<void>;
  async function call(method: string, path: string, read: string, request: Call): Promise<unknown> {
    const common = typeof options.headers === "function" ? await options.headers() : options.headers;
    const headers = new Headers(common);
    new Headers(request.init?.headers).forEach((value, name) => headers.set(name, value));
    for (const [name, value] of given(request.headers)) headers.set(name, value);
    let body = request.raw;
    if (request.json !== undefined) {
      headers.set("Content-Type", "application/json");
      body = JSON.stringify(request.json);
    } else if (request.form !== undefined) {
      body = new URLSearchParams(given(request.form));
    } else if (request.text !== undefined) {
      body = request.text;
    }
    const query = new URLSearchParams(given(request.query)).toString();
    const answer = await send(`${base}${path}${query && `?${query}`}`, {
      credentials: "same-origin",
      ...request.init,
      method,
      headers,
      ...(body === undefined ? {} : { body }),
    });
    if (!answer.ok) {
      const text = await answer.text();
      let problem: unknown = text;
      try {
        problem = JSON.parse(text);
      } catch {
        // A proxy can answer with a page.
      }
      throw new ApiError(answer.status, problem);
    }
    if (read === "json") return answer.json();
    if (read === "text") return answer.text();
    return read === "raw" ? answer : undefined;
  }

  return {
    /** Lists tasks, one page at a time */
    list(input: { query?: ListQuery | undefined; } = {}, init?: RequestInit): Promise<Slice> {
      return call("GET", `/tasks`, "json", { init, query: input.query });
    },
    /** Adds a task */
    add(input: { body: TaskInput; }, init?: RequestInit): Promise<Task> {
      return call("POST", `/tasks`, "json", { init, json: input.body });
    },
    /** Finishes every task and adds a new one */
    startOver(input: { body: TaskInput; }, init?: RequestInit): Promise<Task> {
      return call("POST", `/tasks/start-over`, "json", { init, json: input.body });
    },
    /** Finds one task */
    find(input: { id: number; }, init?: RequestInit): Promise<Task> {
      return call("GET", `/tasks/${part(input.id)}`, "json", { init });
    },
    /** Changes a task */
    change(input: { id: number; body: TaskInput; }, init?: RequestInit): Promise<Task> {
      return call("PUT", `/tasks/${part(input.id)}`, "json", { init, json: input.body });
    },
    /** Removes a task */
    remove(input: { id: number; }, init?: RequestInit): Promise<void> {
      return call("DELETE", `/tasks/${part(input.id)}`, "nothing", { init });
    },
  };
}
