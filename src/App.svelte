<script lang="ts">
  import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
  import Popup from "./popup/Popup.svelte";

  const label = getCurrentWebviewWindow().label;
</script>

{#if label.startsWith("popup-")}
  <Popup />
{/if}
