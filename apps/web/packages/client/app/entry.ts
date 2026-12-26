import { createApp } from "vue";
import { initTheme } from "../modules/theme/index.ts";
import App from "./App.vue";
import { router } from "./router.ts";
import "./styles.css";

initTheme();
createApp(App).use(router).mount("#app");
