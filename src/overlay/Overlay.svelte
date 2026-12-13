<script lang="ts">
  import { invoke } from "@tauri-apps/api/core";
  import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
  import { onMount } from "svelte";

  type Point = { x: number; y: number };

  let start = $state<Point | null>(null);
  let end = $state<Point | null>(null);

  const rect = $derived(
    start && end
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
    invoke("overlay_cancel");
  };

  function down(event: PointerEvent) {
    if (event.button === 2) return cancel();
    if (event.button !== 0) return;
    start = { x: event.clientX, y: event.clientY };
    end = start;
    (event.currentTarget as Element).setPointerCapture(event.pointerId);
  }

  function move(event: PointerEvent) {
    if (start) end = { x: event.clientX, y: event.clientY };
  }

  function up(event: PointerEvent) {
    if (!start || event.button !== 0) return;
    const from = start;
    start = null;
    end = null;
    invoke("overlay_select", { x1: from.x, y1: from.y, x2: event.clientX, y2: event.clientY });
  }

  function onKey(event: KeyboardEvent) {
    if (event.key === "Escape") cancel();
  }

  onMount(() => {
    getCurrentWebviewWindow().listen("qt://overlay-reset", () => {
      start = null;
      end = null;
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
