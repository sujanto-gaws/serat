// First, so that its statement runs before any other module of ours (task #219).
import { takePoint } from "./startupPoints";
import { createPinia } from "pinia";
import { createApp } from "vue";

import App from "./App.vue";
import "./styles/tokens.css";
import "./styles/fonts.css";
import "./styles/prose.css";
import "./style.css";

takePoint("modulesRunMs");
createApp(App).use(createPinia()).mount("#app");
takePoint("mountedMs");
