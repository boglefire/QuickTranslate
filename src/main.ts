import { listen } from "@tauri-apps/api/event";
import { mount } from "svelte";
import "./app.css";
import App from "./App.svelte";

declare global {
  interface Window {
    __QT_THEME__?: string;
  }
}

/** "light" or "dark" forces a theme; empty follows Windows. */
function setTheme(theme: string | undefined) {
  if (theme) document.documentElement.dataset.theme = theme;
  else delete document.documentElement.dataset.theme;
}

setTheme(window.__QT_THEME__);
listen<string>("qt://theme", (event) => setTheme(event.payload));

mount(App, { target: document.getElementById("app")! });
