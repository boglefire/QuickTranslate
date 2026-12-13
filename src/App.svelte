<script lang="ts">
  import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
  import Overlay from "./overlay/Overlay.svelte";
  import Popup from "./popup/Popup.svelte";

  const label = getCurrentWebviewWindow().label;
</script>

{#if label.startsWith("popup-")}
  <Popup />
{:else if label.startsWith("overlay-")}
  <Overlay />
{/if}
