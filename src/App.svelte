<script lang="ts">
  import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
  import Overlay from "./overlay/Overlay.svelte";
  import Popup from "./popup/Popup.svelte";
  import ModelPicker from "./models/ModelPicker.svelte";
  import Settings from "./settings/Settings.svelte";
  import History from "./history/History.svelte";

  const label = getCurrentWebviewWindow().label;
</script>

{#if label.startsWith("popup-")}
  <Popup />
{:else if label.startsWith("overlay-")}
  <Overlay />
{:else if label === "settings"}
  <Settings />
{:else if label === "models"}
  <ModelPicker />
{:else if label === "history"}
  <History />
{/if}
