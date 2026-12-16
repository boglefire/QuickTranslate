<script lang="ts">
  import { invoke } from "@tauri-apps/api/core";
  import { listen } from "@tauri-apps/api/event";
  import { getCurrentWindow } from "@tauri-apps/api/window";
  import { onMount, tick, untrack } from "svelte";
  import { SvelteMap } from "svelte/reactivity";
  import "../lib/ui.css";
  import { painted } from "../lib/format";
  import type { Catalog, ModelInfo, Speed } from "../lib/types";
  import { date, effortLabel, pricePair, providerId, providerOf, shortName, tokens } from "../lib/format";

  type SortKey = "name" | "input" | "price" | "context" | "latency" | "throughput" | "effort" | "created";

  const SLOT_TITLES: Record<string, string> = {
    primary: "기본 모델",
    fallback: "폴백 모델",
    image: "이미지 번역 모델",
    compare: "비교할 모델",
  };
  const PROVIDERS = ["전체", "OpenRouter", "DeepSeek", "Claude", "Codex"];
  const FAST_MS = 1000;

  let models = $state<ModelInfo[]>([]);
  let fetchedAt = $state(0);
  let errors = $state<string[]>([]);
  let missingKeys = $state<string[]>([]);
  let loading = $state(true);
  const speeds = new SvelteMap<string, Speed>();

  let slot = $state("primary");
  let current = $state<string | null>(null);
  let selected = $state<string | null>(null);

  let inUse = $state<string[]>([]);
  let starred = $state<string[]>([]);

  let query = $state("");
  let provider = $state("OpenRouter");
  let imageOnly = $state(false);

  // Filters kept between openings (this PC only).
  type Filters = {
    freeOnly: boolean;
    effortOnly: boolean;
    thinkOff: boolean;
    fastOnly: boolean;
    usedOnly: boolean;
    starOnly: boolean;
    hideVariants: boolean;
    vendor: string;
    released: string;
    /** A number input: empty is "" or null. */
    maxPrice: string | number | null;
    minContext: string;
  };
  const DEFAULT_FILTERS: Filters = {
    freeOnly: false,
    effortOnly: false,
    thinkOff: false,
    fastOnly: false,
    usedOnly: false,
    starOnly: false,
    hideVariants: true,
    vendor: "",
    released: "",
    maxPrice: "",
    minContext: "",
  };
  const FILTERS_KEY = "qt.picker.filters";
  function savedFilters(): Filters {
    try {
      return { ...DEFAULT_FILTERS, ...JSON.parse(localStorage.getItem(FILTERS_KEY) ?? "{}") };
    } catch {
      return { ...DEFAULT_FILTERS };
    }
  }
  let f = $state<Filters>(savedFilters());
  $effect(() => {
    localStorage.setItem(FILTERS_KEY, JSON.stringify(f));
  });
  /** The price cap, or null when the box is empty. */
  const priceCap = $derived(
    f.maxPrice === null || f.maxPrice === "" || !Number.isFinite(Number(f.maxPrice)) ? null : Number(f.maxPrice),
  );
  const filtersChanged = $derived(
    (Object.keys(DEFAULT_FILTERS) as (keyof Filters)[]).some((k) =>
      k === "maxPrice" ? priceCap !== null : f[k] !== DEFAULT_FILTERS[k],
    ),
  );

  // Minimum context per choice, a little under the round number so 127,072 or
  // 1,047,576 still count as 128K or 1M.
  const CONTEXTS: [string, string][] = [
    ["", "전체"],
    ["30000", "32K"],
    ["60000", "64K"],
    ["120000", "128K"],
    ["190000", "200K"],
    ["250000", "256K"],
    ["390000", "400K"],
    ["1000000", "1M"],
    ["1900000", "2M"],
  ];
  const RELEASED: [string, string][] = [
    ["", "전체"],
    ["30", "1개월"],
    ["90", "3개월"],
    ["180", "6개월"],
  ];

  let sortKey = $state<SortKey>("created");
  let sortDir = $state<"ascending" | "descending">("descending");

  let tbody: HTMLTableSectionElement | undefined = $state();

  const collator = new Intl.Collator(undefined, { numeric: true, sensitivity: "base" });

  async function loadContext() {
    const context = await invoke<{ slot: string; current: string | null; in_use: string[]; starred: string[] }>(
      "picker_context",
    );
    slot = context.slot;
    current = context.current;
    inUse = context.in_use;
    starred = context.starred;
    selected = context.current;
    // The image slot needs a model that reads images.
    imageOnly = context.slot === "image" || context.slot.endsWith(":image");
    // OpenRouter first; another provider's tab when the current model is there.
    provider = context.current ? providerOf(context.current) : "OpenRouter";
  }

  async function loadCatalog(force = false) {
    loading = true;
    const catalog = await invoke<Catalog>("models_catalog", { force });
    models = catalog.models;
    fetchedAt = catalog.fetched_at;
    errors = catalog.errors;
    missingKeys = catalog.missing_keys ?? [];
    loading = false;
  }

  /** Fill in the speeds of the rows that will be on screen, briefly. */
  async function speedsNearSelected() {
    const index = Math.max(0, rows.findIndex((m) => m.id === selected));
    const ids = rows
      .slice(Math.max(0, index - 10), index + 11)
      .filter((m) => m.provider === "OpenRouter" && !speeds.has(m.id))
      .map((m) => m.id);
    if (!ids.length) return;
    const fetched = invoke<Speed[]>("models_speeds", { ids }).then((result) => {
      for (const speed of result) speeds.set(speed.id, speed);
    });
    // Waiting longer than this would feel slower than seeing "…".
    await Promise.race([fetched, new Promise((r) => setTimeout(r, 1200))]);
  }

  function resetFilters() {
    f = { ...DEFAULT_FILTERS };
  }

  async function toggleStar(event: MouseEvent, id: string) {
    event.stopPropagation();
    starred = await invoke<string[]>("favorite_model", { model: id, on: !starred.includes(id) });
  }

  /** Get everything for the current slot in place, then show the window. */
  async function prepareAndShow(reloadCatalog: boolean) {
    await loadContext();
    if (reloadCatalog) await loadCatalog();
    await speedsNearSelected();
    await tick();
    scrollToSelected();
    await painted();
    await invoke("window_ready");
    document.querySelector<HTMLInputElement>('input[type="search"]')?.focus();
  }

  onMount(() => {
    prepareAndShow(true);
    // Reopened (the window is kept hidden between uses), maybe for another slot.
    const unlisten = listen("qt://picker-slot", () => {
      query = "";
      prepareAndShow(false);
    });
    return () => {
      unlisten.then((stop) => stop());
    };
  });

  /** Who made the model: the OpenRouter id's first part, or the API's maker. */
  function vendorOf(m: ModelInfo): string {
    if (m.provider === "Claude") return "anthropic";
    if (m.provider === "DeepSeek") return "deepseek";
    if (m.provider === "Codex") return "openai";
    return providerId(m.id).split("/")[0].replace(/^~/, "");
  }

  /** `:free`, `:tee`… variants and `~…-latest` aliases of another model. */
  const isVariant = (m: ModelInfo) => m.provider === "OpenRouter" && /(:[a-z-]+$)|\/~/.test(m.id);

  const words = $derived(query.toLowerCase().split(/\s+/).filter(Boolean));
  const now = Date.now() / 1000;

  // Provider and search first; the vendor list is built from what is left.
  const byProvider = $derived(
    models.filter((m) => {
      if (provider !== "전체" && m.provider !== provider) return false;
      if (words.length) {
        const haystack = `${m.name} ${m.id}`.toLowerCase();
        if (!words.every((w) => haystack.includes(w))) return false;
      }
      return true;
    }),
  );

  const vendors = $derived.by(() => {
    const counts = new Map<string, number>();
    for (const m of byProvider) counts.set(vendorOf(m), (counts.get(vendorOf(m)) ?? 0) + 1);
    return [...counts].sort((a, b) => b[1] - a[1] || collator.compare(a[0], b[0]));
  });

  const filtered = $derived(
    byProvider.filter((m) => {
      // The model the slot uses now always stays in view (but not in the
      // favorites-only view, which shows exactly the starred models).
      if (m.id === current && !f.starOnly) return true;
      const kept = inUse.includes(m.id) || starred.includes(m.id);
      if (imageOnly && !m.image_input) return false;
      if (f.usedOnly && !kept) return false;
      if (f.starOnly && !starred.includes(m.id)) return false;
      if (f.hideVariants && !kept && isVariant(m)) return false;
      if (f.vendor && vendorOf(m) !== f.vendor) return false;
      if (f.freeOnly && !(m.price_in === 0 && m.price_out === 0)) return false;
      if (f.effortOnly && m.efforts.length === 0) return false;
      if (f.thinkOff && !m.efforts.some((e) => e === "none" || e === "minimal")) return false;
      if (f.released && !(m.created !== null && now - m.created <= Number(f.released) * 86400)) return false;
      if (priceCap !== null && !(m.price_out !== null && m.price_out <= priceCap)) return false;
      if (f.minContext && !(m.context !== null && m.context >= Number(f.minContext))) return false;
      if (f.fastOnly) {
        const latency = speeds.get(m.id)?.latency_ms;
        if (latency == null || latency > FAST_MS) return false;
      }
      return true;
    }),
  );

  function sortValue(m: ModelInfo, key: SortKey): number | string | null {
    switch (key) {
      case "name":
        return shortName(m);
      case "input":
        return m.image_input ? 1 : 0;
      case "price":
        return m.price_out;
      case "context":
        return m.context;
      case "latency":
        return speeds.get(m.id)?.latency_ms ?? null;
      case "throughput":
        return speeds.get(m.id)?.throughput ?? null;
      case "effort":
        return m.efforts.length;
      case "created":
        return m.created;
    }
  }

  const rows = $derived.by(() => {
    const factor = sortDir === "ascending" ? 1 : -1;
    return [...filtered].sort((a, b) => {
      const x = sortValue(a, sortKey);
      const y = sortValue(b, sortKey);
      // Unknown values always go last.
      if (x === null && y === null) return 0;
      if (x === null) return 1;
      if (y === null) return -1;
      if (typeof x === "string" && typeof y === "string") return factor * collator.compare(x, y);
      return factor * ((x as number) - (y as number));
    });
  });

  function sortBy(key: SortKey) {
    if (sortKey === key) {
      sortDir = sortDir === "ascending" ? "descending" : "ascending";
    } else {
      sortKey = key;
      // Names read best A→Z; numbers and dates best high-first, except speed.
      sortDir = key === "name" || key === "latency" || key === "price" ? "ascending" : "descending";
    }
  }

  // Speeds come per model from OpenRouter. Rows are asked for in view order,
  // a batch at a time; rows that come into view jump the queue.
  const requested = new Set<string>();
  let queue: string[] = [];
  let working = false;

  async function work() {
    if (working) return;
    working = true;
    while (queue.length) {
      const batch = queue.splice(0, 24);
      batch.forEach((id) => requested.add(id));
      try {
        const result = await invoke<Speed[]>("models_speeds", { ids: batch });
        for (const speed of result) speeds.set(speed.id, speed);
      } catch {
        // Leave them unknown.
      }
      for (const id of batch) if (!speeds.has(id)) speeds.set(id, { id, latency_ms: null, throughput: null });
    }
    working = false;
  }

  $effect(() => {
    const fresh = rows.filter((m) => m.provider === "OpenRouter" && !requested.has(m.id)).map((m) => m.id);
    queue = Array.from(new Set([...fresh, ...queue]));
    untrack(() => work());
  });

  function scrollToSelected() {
    const row = tbody?.querySelector<HTMLTableRowElement>('tr[aria-selected="true"]');
    row?.scrollIntoView({ block: "center" });
  }

  function choose(id: string | null) {
    if (id) invoke("picker_choose", { id });
  }

  function onKeydown(event: KeyboardEvent) {
    if (event.key === "Escape") {
      getCurrentWindow().close();
      return;
    }
    if (event.key === "Enter") {
      event.preventDefault();
      choose(selected);
      return;
    }
    if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      event.preventDefault();
      const index = rows.findIndex((m) => m.id === selected);
      const next = event.key === "ArrowDown" ? index + 1 : index - 1;
      const target = rows[Math.max(0, Math.min(rows.length - 1, next))];
      if (target) {
        selected = target.id;
        tick().then(() =>
          tbody?.querySelector<HTMLTableRowElement>('tr[aria-selected="true"]')?.scrollIntoView({ block: "nearest" }),
        );
      }
    }
  }

  const selectedModel = $derived(models.find((m) => m.id === selected));

  const latencyText = (ms: number | null | undefined) =>
    ms == null ? "—" : ms < 1000 ? `${Math.round(ms)}ms` : `${(ms / 1000).toFixed(1)}초`;

  const minutesAgo = $derived(fetchedAt ? Math.max(0, Math.round((Date.now() / 1000 - fetchedAt) / 60)) : 0);

  const COLUMNS: [SortKey, string, string][] = [
    ["name", "모델", "name"],
    ["input", "입력", "input"],
    ["price", "가격 $/1M", "num"],
    ["context", "context", "num"],
    ["latency", "지연", "num"],
    ["throughput", "처리량", "num"],
    ["effort", "effort", "effort"],
    ["created", "공개일", "num"],
  ];
</script>

<svelte:window onkeydown={onKeydown} />

<main class="window">
  <header>
    <div class="line">
      <h1>{SLOT_TITLES[slot.split(":")[0]] ?? "모델"} 고르기</h1>
      <!-- svelte-ignore a11y_autofocus -->
      <input type="search" placeholder="이름이나 id로 찾기" bind:value={query} autofocus aria-label="모델 검색" />
    </div>
    <div class="line filters">
      <div class="segmented" role="group" aria-label="제공자">
        {#each PROVIDERS as name (name)}
          <button aria-pressed={provider === name} onclick={() => (provider = name)}>{name}</button>
        {/each}
      </div>
    </div>
    <div class="line filters">
      <button class="chip" aria-pressed={imageOnly} onclick={() => (imageOnly = !imageOnly)}>이미지 입력</button>
      <button class="chip" aria-pressed={f.freeOnly} onclick={() => (f.freeOnly = !f.freeOnly)}>무료</button>
      <button class="chip" aria-pressed={f.effortOnly} onclick={() => (f.effortOnly = !f.effortOnly)}>effort 지원</button>
      <button
        class="chip"
        aria-pressed={f.thinkOff}
        title="effort를 none이나 minimal로 보낼 수 있는 모델"
        onclick={() => (f.thinkOff = !f.thinkOff)}>생각 끄기 가능</button
      >
      <button
        class="chip"
        aria-pressed={f.fastOnly}
        title="OpenRouter에서 최근 30분 첫 응답이 {FAST_MS / 1000}초 이하"
        onclick={() => (f.fastOnly = !f.fastOnly)}>빠른 모델</button
      >
      <button
        class="chip"
        aria-pressed={f.starOnly}
        title="☆ 한 모델만 (비교 즐겨찾기)"
        onclick={() => (f.starOnly = !f.starOnly)}>★ 즐겨찾기</button
      >
      <button
        class="chip"
        aria-pressed={f.usedOnly}
        title="기본·폴백·이미지 모델과 ☆ 한 모델"
        onclick={() => (f.usedOnly = !f.usedOnly)}>사용 중</button
      >
      <button
        class="chip"
        aria-pressed={f.hideVariants}
        title=":free, :tee 같은 변형과 ~latest 별칭을 숨김"
        onclick={() => (f.hideVariants = !f.hideVariants)}>변형 숨기기</button
      >
    </div>
    <div class="line filters">
      <label class="select">
        <span class="muted">제작사</span>
        <select bind:value={f.vendor}>
          <option value="">전체</option>
          {#each vendors as [name, count] (name)}
            <option value={name}>{name} ({count})</option>
          {/each}
          {#if f.vendor && !vendors.some(([name]) => name === f.vendor)}
            <option value={f.vendor}>{f.vendor} (0)</option>
          {/if}
        </select>
      </label>
      <label class="select">
        <span class="muted">공개</span>
        <select bind:value={f.released}>
          {#each RELEASED as [value, text] (value)}
            <option {value}>{value ? `${text} 이내` : text}</option>
          {/each}
        </select>
      </label>
      <label class="select">
        <span class="muted">출력 가격</span>
        <input
          class="price"
          type="number"
          min="0"
          step="0.05"
          placeholder="전체"
          bind:value={f.maxPrice}
          aria-label="출력 가격 상한 (100만 토큰당 달러)"
        /><span class="muted">$ 이하</span>
      </label>
      <label class="select">
        <span class="muted">context</span>
        <select bind:value={f.minContext}>
          {#each CONTEXTS as [value, text] (value)}
            <option {value}>{value ? `${text} 이상` : text}</option>
          {/each}
        </select>
      </label>
    </div>
  </header>

  <div class="table-wrap" role="region" aria-labelledby="models-caption" tabindex="-1">
    <table>
      <caption id="models-caption" class="visually-hidden">모델 목록</caption>
      <colgroup>
        <col style="width: 34px" />
        <col />
        <col style="width: 104px" />
        <col style="width: 112px" />
        <col style="width: 84px" />
        <col style="width: 76px" />
        <col style="width: 92px" />
        <col style="width: 200px" />
        <col style="width: 104px" />
      </colgroup>
      <thead>
        <tr>
          <th scope="col" class="star-col"><span class="visually-hidden">즐겨찾기</span></th>
          {#each COLUMNS as [key, label, kind] (key)}
            <th scope="col" class={kind} aria-sort={sortKey === key ? sortDir : undefined}>
              <button type="button" title="눌러서 정렬" onclick={() => sortBy(key)}>
                {label}
                <svg class="sort" viewBox="0 0 12 12" aria-hidden="true"><path d="M3 4.5L6 7.5L9 4.5" /></svg>
              </button>
            </th>
          {/each}
        </tr>
      </thead>
      <tbody bind:this={tbody}>
        {#each rows as m (m.id)}
          {@const speed = speeds.get(m.id)}
          <tr
            aria-selected={m.id === selected}
            class:current={m.id === current}
            onclick={() => (selected = m.id)}
            ondblclick={() => choose(m.id)}
          >
            <td class="star-col">
              <button
                class="star"
                class:on={starred.includes(m.id)}
                aria-pressed={starred.includes(m.id)}
                title={starred.includes(m.id) ? "비교 즐겨찾기에서 빼기" : "비교 즐겨찾기에 넣기"}
                onclick={(event) => toggleStar(event, m.id)}
                ondblclick={(event) => event.stopPropagation()}>{starred.includes(m.id) ? "★" : "☆"}</button
              >
            </td>
            <td class="name">
              <span class="model-name">{shortName(m)}</span>
              {#if m.id === current}<span class="tag">현재</span>{/if}
              <span class="model-id">{m.provider} · {providerId(m.id)}</span>
            </td>
            <td class="input">{m.image_input ? "텍스트·이미지" : "텍스트"}</td>
            <td class="num">{pricePair(m)}</td>
            <td class="num">{tokens(m.context)}</td>
            <td class="num" class:fast={(speed?.latency_ms ?? Infinity) <= FAST_MS}>
              {m.provider === "OpenRouter" ? (speed ? latencyText(speed.latency_ms) : "…") : "—"}
            </td>
            <td class="num">
              {m.provider === "OpenRouter"
                ? speed
                  ? speed.throughput != null
                    ? `${Math.round(speed.throughput)} tok/s`
                    : "—"
                  : "…"
                : "—"}
            </td>
            <td class="effort" title={m.efforts.join(" ")}>
              {m.efforts.length ? m.efforts.map((e) => effortLabel(e, m.effort_toggle)).join(" ") : "—"}
            </td>
            <td class="num">{date(m.created)}</td>
          </tr>
        {/each}
      </tbody>
    </table>
    {#if !loading && rows.length === 0}
      <p class="empty muted">
        {f.starOnly && starred.length === 0
          ? "즐겨찾기한 모델이 없습니다. 목록에서 ☆를 눌러 추가하세요."
          : "조건에 맞는 모델이 없습니다."}
      </p>
    {/if}
  </div>

  <footer>
    <span class="muted summary">
      {#if loading}
        목록을 불러오는 중…
      {:else}
        {rows.length}개 · 목록 {minutesAgo}분 전
        <button class="link" onclick={() => loadCatalog(true)}>새로 고침</button>
        {#if filtersChanged}<button class="link" onclick={resetFilters}>필터 초기화</button>{/if}
        {#if errors.length}<span class="error" title={errors.join("\n")}>· 일부 제공자를 읽지 못했습니다</span>{/if}
        {#if missingKeys.length}<span>· {missingKeys.join("·")} 키를 넣으면 목록에 나옵니다</span>{/if}
      {/if}
    </span>
    <span class="picked">{selectedModel ? shortName(selectedModel) : ""}</span>
    <button class="primary-button" disabled={!selected} onclick={() => choose(selected)}>선택</button>
  </footer>
</main>

<style>
  header {
    padding: 14px 18px 10px;
    display: grid;
    gap: 10px;
    border-bottom: 1px solid var(--faint);
  }

  .line {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 8px;
  }

  h1 {
    margin: 0 8px 0 0;
    font-size: 15px;
    font-weight: 600;
  }

  input[type="search"] {
    flex: 1;
    min-width: 200px;
  }

  .divider {
    width: 1px;
    height: 18px;
    background: var(--line);
    margin: 0 2px;
  }

  .chip {
    min-height: 28px;
    padding: 2px 10px;
    border: 1px solid var(--line);
    border-radius: 14px;
    background: transparent;
    color: var(--muted);
    cursor: pointer;
  }

  .chip:hover {
    color: var(--fg);
  }

  .chip[aria-pressed="true"] {
    border-color: var(--accent);
    color: var(--accent);
  }

  .select {
    display: inline-flex;
    align-items: center;
    gap: 6px;
  }

  .table-wrap {
    flex: 1;
    overflow: auto;
  }

  table {
    width: 100%;
    min-inline-size: 960px;
    border-collapse: collapse;
    table-layout: fixed;
  }

  thead th {
    position: sticky;
    top: 0;
    z-index: 1;
    background: var(--bg);
    box-shadow: inset 0 -1px 0 var(--line);
    font-weight: 500;
    color: var(--muted);
    white-space: nowrap;
    padding: 0;
  }

  th button {
    width: 100%;
    min-height: 32px;
    display: inline-flex;
    align-items: center;
    gap: 4px;
    padding: 4px 10px;
    border: 0;
    background: none;
    color: inherit;
    font: inherit;
    cursor: pointer;
  }

  th.num button {
    justify-content: flex-end;
  }

  th button:hover {
    color: var(--fg);
  }

  .sort {
    width: 10px;
    height: 10px;
    fill: none;
    stroke: currentColor;
    stroke-width: 1.5;
    opacity: 0;
  }

  th[aria-sort] {
    color: var(--fg);
  }

  th[aria-sort] .sort {
    opacity: 1;
  }

  th[aria-sort="ascending"] .sort {
    transform: rotate(180deg);
  }

  td {
    padding: 6px 10px;
    border-bottom: 1px solid var(--faint);
    white-space: nowrap;
    vertical-align: middle;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  td.num {
    text-align: right;
    font-variant-numeric: tabular-nums;
  }



  .model-name {
    font-weight: 500;
  }

  .model-id {
    display: block;
    font-size: 11px;
    color: var(--muted);
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .tag {
    margin-left: 6px;
    padding: 0 5px;
    border-radius: 4px;
    font-size: 11px;
    color: var(--accent);
    box-shadow: inset 0 0 0 1px var(--accent);
  }

  td.input,
  td.effort {
    color: var(--muted);
    font-size: 12px;
  }

  td.fast {
    color: var(--accent);
  }

  tbody tr {
    cursor: default;
  }

  tbody tr:hover {
    background: var(--hover);
  }

  tbody tr[aria-selected="true"] {
    background: var(--selection);
  }

  tbody tr.current td:first-child {
    box-shadow: inset 2px 0 0 var(--accent);
  }

  .empty {
    padding: 24px;
    text-align: center;
  }

  footer {
    display: flex;
    align-items: center;
    gap: 12px;
    padding: 10px 18px;
    border-top: 1px solid var(--faint);
  }

  .summary {
    flex: 1;
    font-size: 12px;
  }

  .summary .error {
    color: var(--danger);
  }

  .picked {
    font-weight: 600;
    max-width: 320px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .star-col {
    width: 34px;
    padding-left: 8px;
    padding-right: 0;
    text-align: center;
  }

  .star {
    width: 24px;
    height: 24px;
    padding: 0;
    border: 0;
    background: transparent;
    color: var(--muted);
    font-size: 15px;
    line-height: 1;
    cursor: pointer;
    opacity: 0;
  }

  tr:hover .star,
  tr[aria-selected="true"] .star,
  .star:focus-visible,
  .star.on {
    opacity: 1;
  }

  .star.on {
    color: var(--accent);
  }

  .price {
    width: 72px;
  }
</style>
