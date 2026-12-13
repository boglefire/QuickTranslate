<script lang="ts">
  import { invoke } from "@tauri-apps/api/core";
  import { LogicalSize } from "@tauri-apps/api/dpi";
  import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
  import { onMount, tick } from "svelte";

  type View = {
    job: number;
    status: "" | "idle" | "waiting" | "streaming" | "done" | "error";
    target_label: string;
    image: boolean;
    model: string;
    effort: string | null;
    text: string;
    started_at_ms: number;
    first_ms: number | null;
    total_ms: number | null;
    error: string | null;
    notice: string | null;
    pinned: boolean;
    font_size: number;
    line_height: number;
  };

  const MAX_AUTO_HEIGHT = 520;
  const win = getCurrentWebviewWindow();

  let view = $state<View | null>(null);
  let now = $state(Date.now());
  let copied = $state(false);
  let article: HTMLElement | undefined = $state();
  let content: HTMLElement | undefined = $state();

  let lastJob = -1;
  let userResized = false;
  // The user sized this window by hand; kept until the window is closed, so a
  // reused window never shrinks below the size the user chose.
  let userSized = false;
  let setWidth = 0;
  let setHeight = 0;
  let lastProgrammaticResize = 0;
  let followBottom = true;

  // The panel's edges must sit on whole device pixels, or the 1px edge line
  // lands between pixels and looks thinner on one side (e.g. at 150% scaling
  // a window 187 px tall is 124.67 CSS px). Snap the panel size down.
  const snapped = () => {
    const ratio = window.devicePixelRatio || 1;
    return {
      width: Math.floor(window.innerWidth * ratio) / ratio,
      height: Math.floor(window.innerHeight * ratio) / ratio,
    };
  };
  let frame = $state(snapped());

  const shortModel = (model: string) => model.split("/").pop() ?? model;
  const seconds = (ms: number) => (ms / 1000).toFixed(1) + "초";

  const busy = $derived(view?.status === "waiting" || view?.status === "streaming");
  const waitingMs = $derived(view && busy && !view.first_ms ? Math.max(0, now - view.started_at_ms) : 0);

  const meta = $derived.by(() => {
    if (!view || !view.model) return "";
    const parts = [view.image ? "이미지" : `→ ${view.target_label}`, shortModel(view.model)];
    if (view.effort) parts.push(view.effort);
    if (view.status === "done" && view.total_ms !== null) {
      parts.push(view.total_ms === 0 ? "캐시" : `${seconds(view.first_ms ?? 0)} / ${seconds(view.total_ms)}`);
    } else if (view.status === "waiting" && waitingMs > 300) {
      parts.push(`${seconds(waitingMs)} 대기`);
    }
    return parts.join(" · ");
  });

  async function apply(next: View) {
    if (next.job !== lastJob) {
      lastJob = next.job;
      userResized = false;
      copied = false;
      followBottom = true;
      // The app resets the window for a new job; that resize is not the user's.
      lastProgrammaticResize = Date.now();
      setWidth = 0;
      setHeight = 0;
    }
    // A closed popup (by the app, e.g. an outside click) starts over at auto size.
    if (next.status === "") userSized = false;
    view = next;
    await tick();
    autoSize();
    if (followBottom && article) article.scrollTop = article.scrollHeight;
  }

  // Grow the window to fit the text while it streams; once the translation is
  // done, also shrink a reused window to fit. Hand-sized windows are left alone.
  async function autoSize() {
    if (userResized || !article || !content) return;
    const chrome = window.innerHeight - article.clientHeight;
    // +2 absorbs sub-pixel line heights so no needless scrollbar appears.
    const wanted = Math.ceil(content.getBoundingClientRect().height + chrome) + 2;
    // Compare with the real window height, not a remembered one: the app may
    // have reset the window since the last measurement.
    const current = window.innerHeight;
    const height = Math.min(MAX_AUTO_HEIGHT, wanted);
    const shrink = view?.status === "done" && !userSized && height < current - 1;
    if (height > current + 1 || shrink) {
      setHeight = height;
      setWidth = window.innerWidth;
      lastProgrammaticResize = Date.now();
      await win.setSize(new LogicalSize(setWidth, setHeight)).catch(() => {});
      lastProgrammaticResize = Date.now();
    }
  }

  // Re-measure whenever the text box changes size (new text, fonts, wrapping).
  $effect(() => {
    if (!content) return;
    const observer = new ResizeObserver(() => autoSize());
    observer.observe(content);
    return () => observer.disconnect();
  });

  function onScroll() {
    if (!article) return;
    followBottom = article.scrollHeight - article.scrollTop - article.clientHeight < 8;
  }

  async function copy() {
    if (!view?.text) return;
    await navigator.clipboard.writeText(view.text.trim());
    copied = true;
    setTimeout(() => (copied = false), 1200);
  }

  const close = () => {
    userSized = false;
    invoke("popup_close");
  };
  const togglePin = () => invoke("popup_set_pinned", { pinned: !view?.pinned });

  function onKey(event: KeyboardEvent) {
    if (event.key === "Escape") close();
  }

  function onWheel(event: WheelEvent) {
    if (!event.ctrlKey || !view) return;
    event.preventDefault();
    const size = view.font_size + (event.deltaY < 0 ? 1 : -1);
    invoke("set_font_size", { size });
  }

  onMount(() => {
    win.listen<View>("qt://view", (event) => apply(event.payload));
    invoke<View | null>("popup_snapshot").then((snapshot) => snapshot && apply(snapshot));
    win.onResized(() => {
      // Resize events from our own setSize calls arrive late; only a size change
      // well after the last programmatic resize is the user's.
      // Our only resizes are the app's reset for a new job and our own setSize.
      if (Date.now() - lastProgrammaticResize < 800) return;
      userResized = true;
      userSized = true;
    });
    const timer = setInterval(() => (now = Date.now()), 100);
    return () => clearInterval(timer);
  });
</script>

<svelte:window onkeydown={onKey} onwheel={onWheel} onresize={() => (frame = snapped())} />

{#if view}
  <main
    class="popup"
    data-tauri-drag-region
    style:width="{frame.width}px"
    style:height="{frame.height}px"
    style:--size="{view.font_size}px"
    style:--leading={view.line_height}
  >
    <div class="grip" data-tauri-drag-region></div>

    <div class="controls" class:pinned={view.pinned}>
      <button title={copied ? "복사됨" : "복사"} onclick={copy} disabled={!view.text}>
        {#if copied}
          <svg viewBox="0 0 16 16"><path d="M3.5 8.5l3 3 6-7" /></svg>
        {:else}
          <svg viewBox="0 0 16 16"><rect x="5.5" y="5.5" width="8" height="8" rx="1.5" /><path d="M10.5 3.5v-.5a1 1 0 0 0-1-1h-6a1 1 0 0 0-1 1v6a1 1 0 0 0 1 1h.5" /></svg>
        {/if}
      </button>
      <button class="pin" class:on={view.pinned} title={view.pinned ? "고정됨: Esc나 ✕로만 닫힘" : "고정: 바깥을 클릭해도 닫히지 않게"} onclick={togglePin}>
        <svg viewBox="0 0 16 16"><path d="M6 2.5h4l-.5 4 2 2v1h-7v-1l2-2z" /><path d="M8 9.5v4" /></svg>
      </button>
      <button title="닫기 (Esc)" onclick={close}>
        <svg viewBox="0 0 16 16"><path d="M4 4l8 8M12 4l-8 8" /></svg>
      </button>
    </div>

    <article bind:this={article} onscroll={onScroll} class:error={view.status === "error"}>
      <div class="content" bind:this={content}><span class="controls-space"></span>{#if view.status === "error"}{view.error}{:else if view.text}{view.text.trimStart()}{#if view.status === "streaming"}<span class="caret"></span>{/if}{:else if busy}<span class="dots"><i></i><i></i><i></i></span>{/if}
      </div>
    </article>

    <footer data-tauri-drag-region>
      <span class="meta" data-tauri-drag-region>{meta}</span>
      {#if view.notice}<span class="notice" data-tauri-drag-region>{view.notice}</span>{/if}
    </footer>
  </main>
{/if}

<style>
  .popup {
    position: relative;
    display: flex;
    flex-direction: column;
    padding: 14px 18px 8px;
    /* No window shadow, so a hairline keeps the edge visible on any background. */
    box-shadow: inset 0 0 0 1px var(--line);
    border-radius: 8px;
    background: var(--bg);
  }

  /* The window itself is transparent; only the rounded panel is painted. */
  :global(html),
  :global(body) {
    background: transparent;
  }

  .grip {
    position: absolute;
    inset: 0 0 auto 0;
    height: 12px;
  }

  article {
    flex: 1;
    min-height: 0;
    overflow-y: auto;
    font-size: var(--size);
    line-height: var(--leading);
    white-space: pre-wrap;
    word-break: keep-all;
    overflow-wrap: anywhere;
    user-select: text;
    cursor: text;
  }

  /* Keeps only the first line clear of the hover controls. */
  .controls-space {
    float: right;
    width: 72px;
    height: 1em;
  }

  article::-webkit-scrollbar {
    width: 10px;
  }

  article::-webkit-scrollbar-thumb {
    border: 3px solid transparent;
    border-radius: 6px;
    background: var(--hover) padding-box;
  }

  article:hover::-webkit-scrollbar-thumb {
    background-color: var(--muted);
  }

  article.error {
    color: var(--danger);
    font-size: 14px;
  }

  footer {
    display: flex;
    gap: 8px;
    align-items: baseline;
    min-height: 24px;
    padding-top: 6px;
    font-size: 12px;
    color: var(--muted);
    white-space: nowrap;
    overflow: hidden;
    user-select: none;
    cursor: default;
  }

  .meta {
    flex-shrink: 0;
    max-width: 100%;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .notice {
    color: var(--accent);
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .controls {
    position: absolute;
    top: 8px;
    right: 8px;
    display: flex;
    gap: 2px;
    opacity: 0;
    transition: opacity 120ms ease;
  }

  .popup:hover .controls {
    opacity: 1;
  }

  /* A pinned window keeps a faint pin visible so its state is never hidden. */
  .controls.pinned {
    opacity: 1;
  }

  .popup:not(:hover) .controls.pinned button:not(.pin) {
    visibility: hidden;
  }

  .controls button {
    width: 26px;
    height: 26px;
    display: grid;
    place-items: center;
    border: 0;
    border-radius: 6px;
    background: transparent;
    color: var(--muted);
    cursor: pointer;
  }

  .controls button:hover:not(:disabled) {
    background: var(--hover);
    color: var(--fg);
  }

  .controls button:disabled {
    opacity: 0.35;
    cursor: default;
  }

  .controls button.on {
    color: var(--accent);
  }

  svg {
    width: 15px;
    height: 15px;
    fill: none;
    stroke: currentColor;
    stroke-width: 1.4;
    stroke-linecap: round;
    stroke-linejoin: round;
  }

  .pin.on svg path:first-child {
    fill: currentColor;
  }

  .caret {
    display: inline-block;
    width: 2px;
    height: 1em;
    margin-left: 2px;
    vertical-align: -0.12em;
    background: var(--accent);
    animation: blink 1s steps(1) infinite;
  }

  .dots {
    display: inline-flex;
    gap: 5px;
    padding-top: 0.55em;
  }

  .dots i {
    width: 5px;
    height: 5px;
    border-radius: 50%;
    background: var(--muted);
    opacity: 0.35;
    animation: pulse 1.2s ease-in-out infinite;
  }

  .dots i:nth-child(2) {
    animation-delay: 0.15s;
  }

  .dots i:nth-child(3) {
    animation-delay: 0.3s;
  }

  @keyframes pulse {
    50% {
      opacity: 0.9;
    }
  }

  @keyframes blink {
    50% {
      opacity: 0;
    }
  }

  @media (prefers-reduced-motion: reduce) {
    .caret,
    .dots i {
      animation: none;
    }
  }
</style>
