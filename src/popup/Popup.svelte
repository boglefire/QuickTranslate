<script lang="ts">
  import { invoke } from "@tauri-apps/api/core";
  import { LogicalPosition, LogicalSize } from "@tauri-apps/api/dpi";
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
    max_height: number;
    line_height: number;
    cost: number | null;
    columns: Column[];
  };

  type Column = {
    id: number;
    model: string;
    effort: string | null;
    status: "waiting" | "streaming" | "done" | "error";
    text: string;
    first_ms: number | null;
    total_ms: number | null;
    error: string | null;
    cost: number | null;
  };

  type Choice = { model: string; effort: string | null; temperature: null; top_p: null };
  type Info = { id: string; name: string; efforts: string[]; image_input: boolean };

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
  const money = (usd: number) =>
    usd === 0 ? "$0" : usd >= 0.01 ? "$" + usd.toFixed(3) : "$" + usd.toPrecision(2);
  const timing = (first: number | null, total: number | null) =>
    total === 0 ? "캐시" : `${seconds(first ?? 0)} / ${seconds(total ?? 0)}`;

  const busy = $derived(view?.status === "waiting" || view?.status === "streaming");
  const waitingMs = $derived(view && busy && !view.first_ms ? Math.max(0, now - view.started_at_ms) : 0);

  const comparing = $derived((view?.columns.length ?? 0) > 0);
  const direction = $derived(view ? (view.image ? "이미지" : `→ ${view.target_label}`) : "");

  /** model · effort · time · cost of the main translation. */
  const mainMeta = $derived.by(() => {
    if (!view || !view.model) return "";
    const parts = [shortModel(view.model)];
    if (view.effort) parts.push(view.effort);
    if (view.status === "done" && view.total_ms !== null) {
      parts.push(timing(view.first_ms, view.total_ms));
      if (view.cost !== null && view.total_ms !== 0) parts.push(money(view.cost));
    } else if (view.status === "waiting" && waitingMs > 300) {
      parts.push(`${seconds(waitingMs)} 대기`);
    }
    return parts.join(" · ");
  });

  // Alone, the footer carries everything; beside comparisons each column has
  // its own head and the footer keeps only the direction.
  const meta = $derived(!view?.model ? "" : comparing ? direction : `${direction} · ${mainMeta}`);

  function columnMeta(c: Column) {
    const parts = [shortModel(c.model)];
    if (c.effort) parts.push(c.effort);
    if (c.status === "done") {
      parts.push(timing(c.first_ms, c.total_ms));
      if (c.cost !== null) parts.push(money(c.cost));
    }
    return parts.join(" · ");
  }

  // ---- comparison ----
  let compareOpen = $state(false);
  let favorites = $state<Choice[]>([]);
  let imageSource = $state(false);
  let picked = $state<Info | null>(null);
  let compareError = $state("");

  const isFavorite = (model: string, effort: string | null) =>
    favorites.some((f) => f.model === model && f.effort === effort);

  async function openCompare() {
    if (!view || view.status === "" || view.status === "error") return;
    compareOpen = !compareOpen;
    compareError = "";
    if (compareOpen) {
      const context = await invoke<{ favorites: Choice[]; image: boolean }>("compare_context");
      favorites = context.favorites;
      imageSource = context.image;
    } else {
      picked = null;
    }
    await tick();
    autoSize();
  }

  async function runCompare(model: string, effort: string | null) {
    compareError = "";
    picked = null;
    const before = view?.columns.length ?? 0;
    try {
      await invoke("compare_run", { model, effort });
      widen(before + 1);
    } catch (err) {
      compareError = String(err);
    }
  }

  const pickModel = () =>
    invoke("picker_open", { which: `compare:${win.label}:${imageSource ? "image" : "text"}` });

  async function onPicked(id: string) {
    const info = await invoke<Info | null>("model_info", { id });
    if (!info || info.efforts.length === 0) {
      runCompare(id, null);
      return;
    }
    picked = info;
    await tick();
    autoSize();
  }

  async function toggleFavorite(model: string, effort: string | null) {
    favorites = await invoke<Choice[]>("favorite_toggle", { model, effort });
  }

  let defaultNote = $state<number | null>(null);
  async function makeDefault(c: Column) {
    try {
      await invoke("compare_make_default", { model: c.model, effort: c.effort, image: imageSource });
      defaultNote = c.id;
      setTimeout(() => (defaultNote = null), 1500);
    } catch (err) {
      compareError = String(err);
    }
  }

  let copiedColumn = $state<number | null>(null);
  async function copyColumn(c: Column) {
    await navigator.clipboard.writeText(c.text.trim());
    copiedColumn = c.id;
    setTimeout(() => (copiedColumn = null), 1200);
  }

  const removeColumn = (id: number) => invoke("compare_remove", { id });

  /** Make room for one more column, keeping the window on screen. */
  async function widen(columns: number) {
    const pane = 380;
    const room = Math.max(window.innerWidth, screen.availWidth - 24);
    const width = Math.min(room, pane * (columns + 1));
    if (width <= window.innerWidth) return;
    lastProgrammaticResize = Date.now();
    await win.setSize(new LogicalSize(width, window.innerHeight)).catch(() => {});
    const position = await win.outerPosition().catch(() => null);
    if (position) {
      const scale = window.devicePixelRatio || 1;
      const left = position.x / scale;
      const screenLeft = (screen as Screen & { availLeft?: number }).availLeft ?? 0;
      const overflow = left + width - (screenLeft + screen.availWidth);
      if (overflow > 0) {
        await win
          .setPosition(new LogicalPosition(Math.max(screenLeft, left - overflow - 8), position.y / scale))
          .catch(() => {});
      }
    }
    lastProgrammaticResize = Date.now();
  }

  async function apply(next: View) {
    if (next.job !== lastJob) {
      lastJob = next.job;
      userResized = false;
      compareOpen = false;
      picked = null;
      compareError = "";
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
    // Every pane is as tall as the tallest one needs; the rest is chrome.
    const panes = [...document.querySelectorAll<HTMLElement>(".pane")];
    const need = Math.max(
      ...panes.map((pane) => {
        const head = pane.querySelector<HTMLElement>(".pane-head")?.offsetHeight ?? 0;
        const body = pane.querySelector<HTMLElement>(".content")?.getBoundingClientRect().height ?? 0;
        return head + body;
      }),
    );
    const panesBox = document.querySelector<HTMLElement>(".panes");
    const chrome = window.innerHeight - (panesBox?.clientHeight ?? article.clientHeight);
    // +2 absorbs sub-pixel line heights so no needless scrollbar appears.
    const wanted = Math.ceil(need + chrome) + 2;
    // Compare with the real window height, not a remembered one: the app may
    // have reset the window since the last measurement.
    const current = window.innerHeight;
    const height = Math.min(view?.max_height || 520, screen.availHeight - 16, wanted);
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
    else if (event.key === "Tab" && !event.ctrlKey && !event.altKey) {
      event.preventDefault();
      openCompare();
    }
  }

  function onContextMenu(event: MouseEvent) {
    event.preventDefault();
    openCompare();
  }

  function onWheel(event: WheelEvent) {
    if (!event.ctrlKey || !view) return;
    event.preventDefault();
    const size = view.font_size + (event.deltaY < 0 ? 1 : -1);
    invoke("set_font_size", { size });
  }

  onMount(() => {
    win.listen<View>("qt://view", (event) => apply(event.payload));
    win.listen<{ slot: string; id: string }>("qt://model-picked", (event) => onPicked(event.payload.id));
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
    oncontextmenu={onContextMenu}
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

    <div class="panes" class:split={comparing}>
      <section class="pane">
        {#if comparing}<div class="pane-head" data-tauri-drag-region><span class="pane-meta" data-tauri-drag-region title={mainMeta}>{mainMeta}</span></div>{/if}
        <article bind:this={article} onscroll={onScroll} class:error={view.status === "error"}>
          <div class="content" bind:this={content}><span class="controls-space"></span>{#if view.status === "error"}{view.error}{:else if view.text}{view.text.trimStart()}{#if view.status === "streaming"}<span class="caret"></span>{/if}{:else if busy}<span class="dots"><i></i><i></i><i></i></span>{/if}
          </div>
        </article>
      </section>

      {#each view.columns as c (c.id)}
        <section class="pane column">
          <div class="pane-head" data-tauri-drag-region>
            <span class="pane-meta" data-tauri-drag-region title={columnMeta(c)}>{columnMeta(c)}</span>
            <span class="pane-actions">
              <button title={copiedColumn === c.id ? "복사됨" : "복사"} onclick={() => copyColumn(c)} disabled={!c.text}>
                {#if copiedColumn === c.id}
                  <svg viewBox="0 0 16 16"><path d="M3.5 8.5l3 3 6-7" /></svg>
                {:else}
                  <svg viewBox="0 0 16 16"><rect x="5.5" y="5.5" width="8" height="8" rx="1.5" /><path d="M10.5 3.5v-.5a1 1 0 0 0-1-1h-6a1 1 0 0 0-1 1v6a1 1 0 0 0 1 1h.5" /></svg>
                {/if}
              </button>
              <button class:on={isFavorite(c.model, c.effort)} title={isFavorite(c.model, c.effort) ? "즐겨찾기에서 빼기" : "즐겨찾기"} onclick={() => toggleFavorite(c.model, c.effort)}>
                <svg viewBox="0 0 16 16" class="star"><path d="M8 2.2l1.7 3.6 3.9.5-2.9 2.7.8 3.9L8 11l-3.5 1.9.8-3.9-2.9-2.7 3.9-.5z" /></svg>
              </button>
              <button class="text-button" title={imageSource ? "이미지 번역 모델로 정하기" : "기본 모델로 정하기"} onclick={() => makeDefault(c)} disabled={c.status !== "done"}>
                {defaultNote === c.id ? "정함" : "기본으로"}
              </button>
              <button title="이 칸 닫기" onclick={() => removeColumn(c.id)}>
                <svg viewBox="0 0 16 16"><path d="M4.5 4.5l7 7M11.5 4.5l-7 7" /></svg>
              </button>
            </span>
          </div>
          <article class:error={c.status === "error"}>
            <div class="content">{#if c.status === "error"}{c.error}{:else if c.text}{c.text.trimStart()}{#if c.status === "streaming"}<span class="caret"></span>{/if}{:else}<span class="dots"><i></i><i></i><i></i></span>{/if}</div>
          </article>
        </section>
      {/each}
    </div>

    {#if compareOpen}
      <div class="compare">
        {#if picked}
          <span class="picked" title={picked.id}>{shortModel(picked.id)}</span>
          <span class="efforts">
            {#each picked.efforts as effort (effort)}
              <button onclick={() => runCompare(picked!.id, effort)}>{effort}</button>
            {/each}
          </span>
          <button class="quiet" title="다른 모델" onclick={pickModel}>바꾸기</button>
        {:else}
          {#each favorites as f (f.model + "|" + f.effort)}
            <button class="chip" title="{f.model} · {f.effort ?? '기본'}" onclick={() => runCompare(f.model, f.effort)}>
              ☆ {shortModel(f.model)}{f.effort ? ` · ${f.effort}` : ""}
            </button>
          {/each}
          <button class="chip add" onclick={pickModel}>+ 모델</button>
        {/if}
        {#if compareError}<span class="compare-error">{compareError}</span>{/if}
      </div>
    {/if}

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

  .panes {
    flex: 1;
    min-height: 0;
    display: flex;
    gap: 0;
  }

  .pane {
    flex: 1 1 0;
    min-width: 0;
    display: flex;
    flex-direction: column;
  }

  .panes.split .pane + .pane {
    margin-left: 14px;
    padding-left: 14px;
    border-left: 1px solid var(--line);
  }

  /* Fixed height: the hover buttons float over it, so nothing below moves. */
  .pane-head {
    position: relative;
    display: flex;
    align-items: center;
    gap: 6px;
    height: 30px;
    padding-bottom: 4px;
    font-size: 12px;
    color: var(--muted);
    white-space: nowrap;
    user-select: none;
  }

  /* The rightmost head sits under the window controls. */
  .panes.split .pane:last-child .pane-head {
    padding-right: 84px;
  }

  .pane-meta {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  /* Hidden until hovered; laid over the end of the head line. */
  .pane-actions {
    position: absolute;
    top: 0;
    right: 0;
    display: none;
    gap: 1px;
    padding-left: 8px;
    background: var(--bg);
  }

  .panes.split .pane:last-child .pane-actions {
    right: 84px;
  }

  .pane:hover .pane-actions {
    display: flex;
  }

  .pane-actions button,
  .compare button {
    height: 24px;
    min-width: 24px;
    display: grid;
    place-items: center;
    padding: 0 6px;
    border: 0;
    border-radius: 6px;
    background: transparent;
    color: var(--muted);
    font: inherit;
    font-size: 12px;
    cursor: pointer;
  }

  .pane-actions button:hover:not(:disabled),
  .compare button:hover {
    background: var(--hover);
    color: var(--fg);
  }

  .pane-actions button:disabled {
    opacity: 0.35;
    cursor: default;
  }

  .pane-actions button.on {
    color: var(--accent);
  }

  .pane-actions button.on .star {
    fill: currentColor;
  }

  .compare {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 4px;
    padding-top: 8px;
    margin-top: 6px;
    border-top: 1px solid var(--line);
    font-size: 12px;
    user-select: none;
  }

  .compare .chip {
    border: 1px solid var(--line);
    color: var(--fg);
  }

  .compare .chip.add {
    color: var(--muted);
  }

  .compare .picked {
    color: var(--fg);
    margin-right: 4px;
  }

  .compare .efforts {
    display: flex;
    gap: 2px;
  }

  .compare .efforts button {
    border: 1px solid var(--line);
    color: var(--fg);
  }

  .compare .quiet {
    margin-left: auto;
  }

  .compare-error {
    color: var(--danger);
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

  /* Above the panes: in a split view the last column's header (a drag area)
     sits under these buttons and would otherwise swallow their clicks. */
  .controls {
    position: absolute;
    z-index: 3;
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
