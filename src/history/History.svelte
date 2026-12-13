<script lang="ts">
  import { invoke } from "@tauri-apps/api/core";
  import { onMount } from "svelte";
  import "../lib/ui.css";
  import { painted } from "../lib/format";

  type Summary = {
    id: number;
    at_ms: number;
    image: boolean;
    source: string;
    text: string;
    model: string;
    effort: string | null;
    thumb: string | null;
  };

  let items = $state<Summary[] | null>(null);
  let query = $state("");
  let confirmClear = $state(false);

  const shortModel = (model: string) => model.split("/").pop() ?? model;

  const timeOf = (ms: number) => {
    const date = new Date(ms);
    const today = new Date().toDateString() === date.toDateString();
    const clock = date.toLocaleTimeString("ko-KR", { hour: "2-digit", minute: "2-digit", hour12: false });
    return today ? clock : `어제 ${clock}`;
  };

  const shown = $derived.by(() => {
    if (!items) return [];
    const q = query.trim().toLowerCase();
    if (!q) return items;
    return items.filter((i) => `${i.source} ${i.text} ${i.model}`.toLowerCase().includes(q));
  });

  async function load() {
    items = await invoke<Summary[]>("history_list");
  }

  const open = (id: number) => invoke("history_open", { id });

  async function clearAll() {
    if (!confirmClear) {
      confirmClear = true;
      setTimeout(() => (confirmClear = false), 3000);
      return;
    }
    await invoke("history_clear");
    confirmClear = false;
    await load();
  }

  function onKey(event: KeyboardEvent) {
    if (event.key === "Escape") window.close();
  }

  onMount(() => {
    load()
      .then(painted)
      .then(() => invoke("window_ready"));
    // Translations finished while the window is open show up when it is focused again.
    const refresh = () => load();
    window.addEventListener("focus", refresh);
    return () => window.removeEventListener("focus", refresh);
  });
</script>

<svelte:window onkeydown={onKey} />

<main class="window">
  <header>
    <input type="search" placeholder="검색" bind:value={query} aria-label="기록 검색" />
    <button class="link" class:danger={confirmClear} onclick={clearAll} disabled={!items?.length}>
      {confirmClear ? "한 번 더 누르면 모두 지웁니다" : "기록 지우기"}
    </button>
  </header>

  {#if items && shown.length === 0}
    <p class="empty muted">
      {items.length === 0 ? "최근 24시간 동안 번역한 기록이 없습니다." : "검색과 맞는 기록이 없습니다."}
    </p>
  {:else}
    <ul>
      {#each shown as item (item.id)}
        <li>
          <button class="item" onclick={() => open(item.id)} title="번역 창으로 다시 열기">
            {#if item.thumb}
              <img src={item.thumb} alt="" />
            {:else if item.image}
              <span class="thumb-missing muted">이미지</span>
            {/if}
            <span class="lines">
              {#if item.source}<span class="source">{item.source}</span>{/if}
              <span class="text">{item.text}</span>
              <span class="meta muted">{timeOf(item.at_ms)} · {shortModel(item.model)}{item.effort ? ` · ${item.effort}` : ""}</span>
            </span>
          </button>
        </li>
      {/each}
    </ul>
  {/if}

  <footer class="muted">이 PC에만 암호화해 보관하고 24시간이 지나면 지웁니다.</footer>
</main>

<style>
  header {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 12px 16px 10px;
  }

  header input {
    flex: 1;
  }

  .link.danger {
    color: var(--danger);
  }

  .link:disabled {
    color: var(--muted);
    cursor: default;
  }

  ul {
    flex: 1;
    min-height: 0;
    overflow-y: auto;
    margin: 0;
    padding: 0 8px;
    list-style: none;
  }

  .item {
    width: 100%;
    display: flex;
    gap: 10px;
    align-items: flex-start;
    padding: 9px 8px;
    border: 0;
    border-radius: 6px;
    background: transparent;
    color: var(--fg);
    font: inherit;
    text-align: left;
    cursor: pointer;
  }

  .item:hover {
    background: var(--hover);
  }

  li + li .item {
    border-top: 1px solid var(--line);
    border-radius: 0;
  }

  li + li .item:hover {
    border-radius: 6px;
  }

  img,
  .thumb-missing {
    flex: none;
    width: 72px;
    height: 44px;
    object-fit: cover;
    object-position: left top;
    border-radius: 4px;
    background: var(--hover);
  }

  .thumb-missing {
    display: grid;
    place-items: center;
    font-size: 11px;
  }

  .lines {
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: 1px;
  }

  .source,
  .text {
    overflow: hidden;
    white-space: nowrap;
    text-overflow: ellipsis;
  }

  .source {
    color: var(--muted);
  }

  .meta {
    font-size: 11.5px;
  }

  .empty {
    flex: 1;
    padding: 24px 16px;
  }

  footer {
    padding: 8px 16px 10px;
    font-size: 11.5px;
  }
</style>
