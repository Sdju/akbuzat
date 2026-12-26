<script setup lang="ts">
import { RouterView } from "vue-router";
import { provideCommandHost } from "../modules/ui/commands/index.ts";
import AppShell from "./layouts/AppShell.vue";

provideCommandHost();
</script>

<template>
  <AppShell>
    <RouterView />
  </AppShell>
</template>
