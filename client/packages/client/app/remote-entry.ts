import { createApp } from "vue";
import { initTheme } from "../modules/theme/index.ts";
import RemoteApp from "./RemoteApp.vue";
import "./styles.css";

initTheme();
createApp(RemoteApp).mount("#app");
