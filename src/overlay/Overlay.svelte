<script lang="ts">
  import { invoke } from "@tauri-apps/api/core";
  import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
  import { onMount, tick } from "svelte";

  type Point = { x: number; y: number };

  type Rect = { left: number; top: number; width: number; height: number };

  let start = $state<Point | null>(null);
  let end = $state<Point | null>(null);
  // While the pointer is on this monitor its own events draw the rectangle at
  // once. Once it leaves (or on another monitor), the rectangle the app sends
  // from the real cursor is used: this page's points go wrong off its monitor.
  let local = $state(false);
  let dragging = $state(false);
  let viewport = $state({ width: window.innerWidth, height: window.innerHeight });
  let shared = $state<Rect | null>(null);
  // This monitor's still picture (the screen is frozen while selecting).
  type Strip = { url: string; top: number; height: number };
  let shots = $state<Strip[]>([]);
  let shotImages: HTMLImageElement[] = $state([]);

  const rect = $derived(
    start && end && local
      ? {
          left: Math.min(start.x, end.x),
          top: Math.min(start.y, end.y),
          width: Math.abs(start.x - end.x),
          height: Math.abs(start.y - end.y),
        }
      : dragging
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
    local = true;
    // No pointer capture: on a monitor at negative screen x WebView2 then
    // reports clientX as 0 for the whole drag.
    invoke("overlay_down", { x: event.clientX, y: event.clientY });
  }

  function move(event: PointerEvent) {
    if (!start) return;
    // Off this monitor the point reads pinned to the window's edge.
    const { clientX: x, clientY: y } = event;
    local = x > 0.5 && y > 0.5 && x < window.innerWidth - 0.5 && y < window.innerHeight - 0.5;
    if (local) end = { x, y };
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
    win.listen<{ shots: Strip[] }>("qt://overlay-reset", async (event) => {
      start = null;
      end = null;
      dragging = false;
      shared = null;
      local = false;
      const t0 = performance.now();
      shots = event.payload.shots;
      // Show the window only once the picture is decoded and painted, so it
      // never flashes black.
      await tick();
      const t1 = performance.now();
      try {
        await Promise.all(shotImages.slice(0, shots.length).map((image) => image?.decode()));
      } catch {
        // Show anyway: a missing picture is better than no selection.
      }
      const t2 = performance.now();
      requestAnimationFrame(() =>
        requestAnimationFrame(() => {
          const t3 = performance.now();
          const ms = (a: number, b: number) => Math.round(b - a);
          invoke("overlay_ready", {
            timing: `dom ${ms(t0, t1)} decode ${ms(t1, t2)} frames ${ms(t2, t3)} ms`,
          });
        }),
      );
    });
    win.listen("qt://overlay-clear", () => {
      start = null;
      end = null;
      dragging = false;
      shared = null;
      local = false;
      shots = [];
    });
    win.listen<{ rect: Rect | null; here: boolean }>("qt://overlay-drag", (event) => {
      dragging = true;
      shared = event.payload.rect;
      // The cursor left this monitor: this page gets no more pointer events,
      // so draw the app's rectangle (it follows the real cursor).
      if (!event.payload.here) local = false;
    });
  });
</script>

<svelte:window
  onkeydown={onKey}
  onresize={() => (viewport = { width: window.innerWidth, height: window.innerHeight })}
/>

{#each shots as strip, i (strip.url)}
  <img
    class="shot"
    src={strip.url}
    alt=""
    draggable="false"
    style:top="{strip.top * 100}vh"
    style:height="{strip.height * 100}vh"
    bind:this={shotImages[i]}
  />
{/each}

<main
  class="overlay"
  class:selecting={rect}
  onpointerdown={down}
  onpointermove={move}
  onpointerup={up}
  oncontextmenu={(event) => event.preventDefault()}
>
  <!-- The dim around the selection and its outline are full-screen layers
       that only move and scale (transforms), so the GPU composites them
       without repainting a 4K screen on every mouse move. -->
  {#if rect}
    {@const W = viewport.width}
    {@const H = viewport.height}
    {@const right = rect.left + rect.width}
    {@const bottom = rect.top + rect.height}
    <div class="dim" style:transform="translate(0, {rect.top - H}px)"></div>
    <div class="dim" style:transform="translate(0, {bottom}px)"></div>
    <div
      class="dim"
      style:transform="translate({rect.left - W}px, {rect.top}px) scale(1, {rect.height / H})"
    ></div>
    <div
      class="dim"
      style:transform="translate({right}px, {rect.top}px) scale(1, {rect.height / H})"
    ></div>
    <div class="line h" style:transform="translate({rect.left}px, {rect.top - 1}px) scale({rect.width / W}, 1)"></div>
    <div class="line h" style:transform="translate({rect.left}px, {bottom}px) scale({rect.width / W}, 1)"></div>
    <div class="line v" style:transform="translate({rect.left - 1}px, {rect.top}px) scale(1, {rect.height / H})"></div>
    <div class="line v" style:transform="translate({right}px, {rect.top}px) scale(1, {rect.height / H})"></div>
  {/if}
</main>

<style>
  :global(html),
  :global(body) {
    margin: 0;
    background: #000;
    overflow: hidden;
  }

  .shot {
    position: fixed;
    left: 0;
    width: 100vw;
    display: block;
    pointer-events: none;
    user-select: none;
  }

  .overlay {
    position: fixed;
    inset: 0;
    overflow: hidden;
    cursor: crosshair;
    background: rgba(0, 0, 0, 0.28);
    user-select: none;
  }

  /* While dragging, the dim comes from the four layers around the selection. */
  .overlay.selecting {
    background: transparent;
  }

  .dim,
  .line {
    position: absolute;
    left: 0;
    top: 0;
    transform-origin: 0 0;
    will-change: transform;
    pointer-events: none;
  }

  .dim {
    width: 100vw;
    height: 100vh;
    background: rgba(0, 0, 0, 0.28);
  }

  .line {
    background: rgba(255, 255, 255, 0.9);
  }

  .line.h {
    width: 100vw;
    height: 1px;
  }

  .line.v {
    width: 1px;
    height: 100vh;
  }
</style>
