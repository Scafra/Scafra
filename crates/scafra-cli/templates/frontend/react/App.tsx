import { useCallback, useEffect, useState, type FormEvent } from "react";

import { createClient, type Task } from "./api";

const api = createClient({ baseUrl: "/api" });

export function App() {
  const [tasks, setTasks] = useState<Task[]>([]);
  const [title, setTitle] = useState("");
  const [problem, setProblem] = useState("");

  const load = useCallback(async () => {
    setTasks((await api.list({ query: { size: 100 } })).items);
  }, []);

  /** Does something, and shows the list again or what went wrong. */
  const run = useCallback(
    async (work?: () => Promise<unknown>) => {
      try {
        await work?.();
        await load();
        setProblem("");
        return true;
      } catch (error) {
        setProblem(error instanceof Error ? error.message : String(error));
        return false;
      }
    },
    [load],
  );

  useEffect(() => {
    void run();
  }, [run]);

  const add = async (event: FormEvent) => {
    event.preventDefault();
    if (await run(() => api.add({ body: { title } }))) setTitle("");
  };

  return (
    <main>
      <h1>Tasks</h1>
      <form onSubmit={add}>
        <input
          aria-label="A new task"
          value={title}
          onChange={(event) => setTitle(event.target.value)}
          maxLength={200}
          required
        />
        <button>Add</button>
      </form>
      {problem && <p role="alert">{problem}</p>}
      <ul>
        {tasks.map((task) => (
          <li key={task.id}>
            <label className={task.done ? "done" : ""}>
              <input
                type="checkbox"
                checked={task.done}
                onChange={() =>
                  void run(() =>
                    api.change({ id: task.id, body: { title: task.title, done: !task.done } }),
                  )
                }
              />{" "}
              {task.title}
            </label>
            <button
              aria-label={`Remove ${task.title}`}
              onClick={() => void run(() => api.remove({ id: task.id }))}
            >
              Remove
            </button>
          </li>
        ))}
      </ul>
    </main>
  );
}
