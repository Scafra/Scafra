<script setup lang="ts">
import { onMounted, ref } from "vue";

import { createClient, type Task } from "./api";

const api = createClient({ baseUrl: "/api" });
const tasks = ref<Task[]>([]);
const title = ref("");
const problem = ref("");

/** Does something, and shows the list again or what went wrong. */
async function run(work?: () => Promise<unknown>): Promise<boolean> {
  try {
    await work?.();
    tasks.value = (await api.list({ query: { size: 100 } })).items;
    problem.value = "";
    return true;
  } catch (error) {
    problem.value = error instanceof Error ? error.message : String(error);
    return false;
  }
}

async function add() {
  if (await run(() => api.add({ body: { title: title.value } }))) title.value = "";
}

function change(task: Task) {
  return run(() => api.change({ id: task.id, body: { title: task.title, done: !task.done } }));
}

onMounted(() => run());
</script>

<template>
  <main>
    <h1>Tasks</h1>
    <form @submit.prevent="add">
      <input v-model="title" aria-label="A new task" maxlength="200" required />
      <button>Add</button>
    </form>
    <p v-if="problem" role="alert">{{ problem }}</p>
    <ul>
      <li v-for="task in tasks" :key="task.id">
        <label :class="{ done: task.done }">
          <input type="checkbox" :checked="task.done" @change="change(task)" />
          {{ task.title }}
        </label>
        <button
          :aria-label="`Remove ${task.title}`"
          @click="run(() => api.remove({ id: task.id }))"
        >
          Remove
        </button>
      </li>
    </ul>
  </main>
</template>
