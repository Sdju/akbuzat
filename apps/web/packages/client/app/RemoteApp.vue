<script setup lang="ts">
import { RemoteConsole } from "../modules/remote-console/index.ts";
import { provideCommandHost } from "../modules/ui/commands/index.ts";

provideCommandHost();
</script>

<template>
  <RemoteConsole />
</template>
