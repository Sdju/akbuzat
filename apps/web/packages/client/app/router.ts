import { createRouter, createWebHistory } from "vue-router";
import AppsPage from "../pages/apps.vue";
import ClientsPage from "../pages/clients.vue";
import EventsPage from "../pages/events.vue";
import RpcPage from "../pages/rpc.vue";
import ServicesPage from "../pages/services.vue";

export const router = createRouter({
  history: createWebHistory(),
  routes: [
    { path: "/", name: "apps", component: AppsPage },
    { path: "/services", name: "services", component: ServicesPage },
    { path: "/events", name: "events", component: EventsPage },
    { path: "/clients", name: "clients", component: ClientsPage },
    { path: "/rpc", name: "rpc", component: RpcPage },
    { path: "/:pathMatch(.*)*", redirect: "/" },
  ],
});
