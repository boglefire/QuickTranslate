<script lang="ts">
  import { invoke } from "@tauri-apps/api/core";
  import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
  import { onMount } from "svelte";

  type Point = { x: number; y: number };

  type Rect = { left: number; top: number; width: number; height: number };

  let start = $state<Point | null>(null);
  let end = $state<Point | null>(null);
  // Sent by the app from the real cursor, for every monitor; preferred over
  // this page's own pointer points, which go wrong once the drag leaves it.
  let dragging = $state(false);
  let shared = $state<Rect | null>(null);

  const rect = $derived(
    dragging
      ? shared
      : start && end
      ? {
          left: Math.min(start.x, end.x),
          top: Math.min(start.y, end.y),
          width: Math.abs(start.x - end.x),
          height: Math.abs(start.y - end.y),
        }
      : null,
  );

  const cancel = () => {
    start = null;
    end = null;
    dragging = false;
    shared = null;
    invoke("overlay_cancel");
  };

  function down(event: PointerEvent) {
    if (event.button === 2) return cancel();
    if (event.button !== 0) return;
    start = { x: event.clientX, y: event.clientY };
    end = start;
    // No pointer capture: on a monitor at negative screen x WebView2 then
    // reports clientX as 0 for the whole drag.
    invoke("overlay_down", { x: event.clientX, y: event.clientY });
  }

  function move(event: PointerEvent) {
    if (start) end = { x: event.clientX, y: event.clientY };
  }

  // A drag may end on another monitor's overlay, so every overlay reports it.
  function up(event: PointerEvent) {
    if (event.button !== 0) return;
    start = null;
    end = null;
    dragging = false;
    shared = null;
    // The app ends the region at the real cursor (this point can be wrong
    // once the drag has left this monitor).
    invoke("overlay_up");
  }

  function onKey(event: KeyboardEvent) {
    if (event.key === "Escape") cancel();
  }

  onMount(() => {
    const win = getCurrentWebviewWindow();
    win.listen("qt://overlay-reset", () => {
      start = null;
      end = null;
      dragging = false;
      shared = null;
    });
    win.listen<Rect | null>("qt://overlay-drag", (event) => {
      dragging = true;
      shared = event.payload;
    });
  });
</script>

<svelte:window onkeydown={onKey} />

<main
  class="overlay"
  class:selecting={rect}
  onpointerdown={down}
  onpointermove={move}
  onpointerup={up}
  oncontextmenu={(event) => event.preventDefault()}
>
  {#if rect}
    <div
      class="selection"
      style:left="{rect.left}px"
      style:top="{rect.top}px"
      style:width="{rect.width}px"
      style:height="{rect.height}px"
    ></div>
  {/if}
</main>

<style>
  :global(html),
  :global(body) {
    background: transparent;
  }

  .overlay {
    position: fixed;
    inset: 0;
    cursor: crosshair;
    background: rgba(0, 0, 0, 0.28);
    user-select: none;
  }

  /* While dragging, the dim moves onto the selection's shadow so the region stays clear. */
  .overlay.selecting {
    background: transparent;
  }

  .selection {
    position: absolute;
    /* Almost transparent rather than fully, so the area still takes the mouse. */
    background: rgba(255, 255, 255, 0.01);
    outline: 1px solid rgba(255, 255, 255, 0.9);
    box-shadow: 0 0 0 100vmax rgba(0, 0, 0, 0.28);
  }
</style>
