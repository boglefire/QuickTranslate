<script lang="ts">
  import { invoke } from "@tauri-apps/api/core";
  import { listen } from "@tauri-apps/api/event";
  import { onMount, tick } from "svelte";
  import "../lib/ui.css";
  import { painted } from "../lib/format";
  import type { Catalog, ModelChoice, ModelInfo, Settings, SettingsState, Slot } from "../lib/types";
  import { LANGUAGES, effortLabel, pricePair, providerId, providerOf, shortName } from "../lib/format";
  import HotkeyInput from "./HotkeyInput.svelte";

  let settings = $state<Settings | null>(null);
  let keys = $state<Record<string, boolean>>({});
  let catalog = $state<Map<string, ModelInfo>>(new Map());
  let status = $state<{ text: string; error: boolean } | null>(null);
  let keyDrafts = $state<Record<string, string>>({ openrouter: "", deepseek: "", claude: "" });

  let savedSnapshot = "";
  let saveTimer: ReturnType<typeof setTimeout> | undefined;
  let statusTimer: ReturnType<typeof setTimeout> | undefined;

  function showStatus(text: string, error = false) {
    status = { text, error };
    clearTimeout(statusTimer);
    if (!error) statusTimer = setTimeout(() => (status = null), 1600);
  }

  async function load() {
    const state = await invoke<SettingsState>("settings_get");
    savedSnapshot = JSON.stringify(state.settings);
    settings = state.settings;
    keys = state.keys;
  }

  // ---- settings file ----
  type Preview = { path: string; changes: { label: string; before: string; after: string }[]; has_keys: boolean };
  let exportKeys = $state(false);
  let exportPassword = $state("");
  let exportPassword2 = $state("");
  let preview = $state<Preview | null>(null);
  let importPassword = $state("");
  let busy = $state(false);

  const exportReady = $derived(
    !exportKeys || (exportPassword.length >= 12 && exportPassword === exportPassword2),
  );
  const exportHint = $derived(
    !exportKeys
      ? ""
      : exportPassword.length < 12
        ? "12자 이상"
        : exportPassword !== exportPassword2
          ? "두 칸이 다릅니다"
          : "이 비밀번호가 없으면 키를 열 수 없습니다",
  );

  async function doExport() {
    busy = true;
    try {
      const path = await invoke<string | null>("settings_export", {
        includeKeys: exportKeys,
        password: exportKeys ? exportPassword : null,
      });
      if (path) {
        showStatus(`저장함: ${path}`);
        exportPassword = exportPassword2 = "";
      }
    } catch (err) {
      showStatus(String(err), true);
    } finally {
      busy = false;
    }
  }

  async function pickImport() {
    try {
      preview = await invoke<Preview | null>("settings_import_preview");
      importPassword = "";
    } catch (err) {
      showStatus(String(err), true);
    }
  }

  async function applyImport(withKeys: boolean) {
    busy = true;
    try {
      const result = await invoke<{ keys_saved: string[] }>("settings_import_apply", {
        password: withKeys ? importPassword : null,
      });
      preview = null;
      importPassword = "";
      await load();
      showStatus(result.keys_saved.length ? `가져옴 · 키 ${result.keys_saved.length}개 저장` : "가져옴");
    } catch (err) {
      showStatus(String(err), true);
    } finally {
      busy = false;
    }
  }

  // ---- version / update ----
  type UpdateStatus = { current: string; available: string | null };
  let update = $state<UpdateStatus | null>(null);
  let updateNote = $state("");

  async function checkUpdate() {
    busy = true;
    updateNote = "확인 중…";
    try {
      update = await invoke<UpdateStatus>("update_check");
      updateNote = update.available ? "" : "최신 버전입니다";
    } catch (err) {
      updateNote = String(err);
    } finally {
      busy = false;
    }
  }

  async function installUpdate() {
    busy = true;
    updateNote = "내려받는 중… 끝나면 다시 시작합니다";
    try {
      await invoke("update_install");
    } catch (err) {
      updateNote = String(err);
      busy = false;
    }
  }

  async function loadCatalog(force = false) {
    const result = await invoke<Catalog>("models_catalog", { force });
    catalog = new Map(result.models.map((m) => [m.id, m]));
  }

  async function save(snapshot: string) {
    try {
      await invoke("settings_save", { settings: JSON.parse(snapshot) });
      savedSnapshot = snapshot;
      showStatus("저장됨");
    } catch (err) {
      showStatus(String(err), true);
      // Show what was actually kept (for example the previous hotkeys).
      await load();
    }
  }

  // Every change is saved shortly after it is made; there is no Save button.
  $effect(() => {
    if (!settings) return;
    const snapshot = JSON.stringify(settings);
    if (snapshot === savedSnapshot) return;
    clearTimeout(saveTimer);
    saveTimer = setTimeout(() => save(snapshot), 250);
  });

  onMount(() => {
    // Show the window only once names and values are filled in.
    invoke<UpdateStatus>("update_status").then((status) => (update = status));
    Promise.allSettled([load(), loadCatalog()])
      .then(() => tick())
      .then(painted)
      .then(() => invoke("window_ready"));
    const unlisten = listen<{ slot: Slot; id: string }>("qt://model-picked", (event) => {
      choose(event.payload.slot, event.payload.id);
    });
    // A popup changed the default model or the favorites.
    const unlistenChanged = listen("qt://settings-changed", () => load());
    return () => {
      unlisten.then((stop) => stop());
      unlistenChanged.then((stop) => stop());
    };
  });

  const choiceFor = (slot: Slot): ModelChoice | null =>
    !settings ? null : slot === "image" ? settings.image_model : settings[slot];

  /** Put a picked model in a slot, dropping options the new model does not take. */
  function choose(slot: Slot, id: string) {
    if (!settings) return;
    const info = catalog.get(id);
    const previous = choiceFor(slot);
    // Sampling values belong to a model, so a new model starts from its own
    // defaults. The effort is kept when the new model takes it.
    const next: ModelChoice = {
      model: id,
      effort: previous?.effort ?? null,
      temperature: null,
      top_p: null,
    };
    if (info && next.effort && !info.efforts.includes(next.effort)) next.effort = null;
    if (slot === "image") settings.image_model = next;
    else settings[slot] = next;
    // The catalog may not know a model added since it was read.
    if (!info) loadCatalog(true);
  }

  const pick = (slot: Slot) => invoke("picker_open", { which: slot });

  /** Effort choices for a model: "기본" (provider default) plus what it takes. */
  function effortOptions(choice: ModelChoice) {
    const info = catalog.get(choice.model);
    const known = info ? info.efforts : ["none", "low", "medium", "high"];
    const options = [...known];
    if (choice.effort && !options.includes(choice.effort)) options.push(choice.effort);
    return { info, options };
  }

  async function saveKey(provider: string) {
    const value = keyDrafts[provider].trim();
    if (!value) return;
    try {
      keys = await invoke<Record<string, boolean>>("key_set", { provider, value });
      keyDrafts[provider] = "";
      showStatus("키를 저장했습니다");
      if (provider === "claude") loadCatalog(true);
    } catch (err) {
      showStatus(String(err), true);
    }
  }

  async function deleteKey(provider: string) {
    try {
      keys = await invoke<Record<string, boolean>>("key_set", { provider, value: "" });
      showStatus("키를 지웠습니다");
    } catch (err) {
      showStatus(String(err), true);
    }
  }

  const KEY_ROWS: [string, string][] = [
    ["openrouter", "OpenRouter"],
    ["deepseek", "DeepSeek"],
    ["claude", "Claude"],
  ];

  const step = (value: number, delta: number, min: number, max: number, digits = 0) =>
    Math.min(max, Math.max(min, +(value + delta).toFixed(digits)));

  const numberOrNull = (text: string) => (text.trim() === "" ? null : Number(text));
</script>

{#snippet modelRow(slot: Slot, label: string)}
  {@const choice = choiceFor(slot)}
  {@const info = choice ? catalog.get(choice.model) : undefined}
  <div class="row aligned">
    <span class="label">{label}</span>
    <div class="control">
      <button class="model" onclick={() => pick(slot)}>
        {#if choice && choice.model}
          <span class="model-name">{info ? shortName(info) : providerId(choice.model)}</span>
          <span class="model-meta">
            {info?.provider ?? providerOf(choice.model)}
            {#if info}· {info.image_input ? "텍스트·이미지" : "텍스트"} · {pricePair(info)}{/if}
          </span>
        {:else}
          <span class="model-name empty">{slot === "image" ? "기본 모델 사용" : "없음"}</span>
        {/if}
        <svg class="chevron" viewBox="0 0 16 16" aria-hidden="true"><path d="M6 3.5l4.5 4.5L6 12.5" /></svg>
      </button>
    </div>
    {#if slot !== "primary" && choice && choice.model}
      <div class="trail">
        <button
          class="link"
          title={slot === "image" ? "이미지도 기본 모델로 번역" : "폴백 쓰지 않기"}
          onclick={() => {
            if (!settings) return;
            if (slot === "image") settings.image_model = null;
            else settings.fallback = { model: "", effort: null, temperature: null, top_p: null };
          }}>해제</button
        >
      </div>
    {/if}
  </div>
  {#if choice && choice.model}
    {@const { info: model, options } = effortOptions(choice)}
    <div class="row sub aligned">
      <span class="label">effort</span>
      <div class="control">
        {#if model && model.efforts.length === 0}
          <span class="muted">이 모델은 effort를 고를 수 없습니다</span>
        {:else}
          <div class="segmented fill" role="group" aria-label="{label} effort">
            {#each options as effort (effort)}
              {@const unsupported = !!model && !model.efforts.includes(effort)}
              <!-- Nothing chosen: the lowest level the model takes is used. -->
              <button
                class:unsupported
                aria-pressed={choice.effort === effort ||
                  (choice.effort === null && !!model && effort === model.efforts[0])}
                title={unsupported
                  ? "이 모델이 지원하지 않는 값"
                  : model?.default_effort === effort
                    ? "모델이 정한 기본값"
                    : undefined}
                onclick={() => (choice.effort = effort)}>{effortLabel(effort, !!model?.effort_toggle)}</button
              >
            {/each}
          </div>
        {/if}
      </div>
    </div>
  {/if}
{/snippet}

<main class="window">
  {#if settings}
    <div class="page">
      <section>
        <h2>번역 모델</h2>
        {@render modelRow("primary", "기본")}
        {@render modelRow("fallback", "폴백")}
        <p class="hint">기본 모델이 실패하거나 첫 글자가 늦을 때만 폴백 모델로 다시 보냅니다.</p>
        {@render modelRow("image", "이미지")}
      </section>

      <section>
        <h2>API 키</h2>
        {#each KEY_ROWS as [provider, name] (provider)}
          <form
            class="row aligned"
            onsubmit={(event) => {
              event.preventDefault();
              saveKey(provider);
            }}
          >
            <label class="label" for="key-{provider}">{name}</label>
            <div class="control">
              <input
                id="key-{provider}"
                type="password"
                autocomplete="off"
                spellcheck="false"
                placeholder={keys[provider] ? "저장됨 · 바꾸려면 새 키 입력" : "키를 붙여 넣고 Enter"}
                bind:value={keyDrafts[provider]}
                onblur={() => saveKey(provider)}
              />
            </div>
            {#if keys[provider]}
              <div class="trail">
                <button type="button" class="link" onclick={() => deleteKey(provider)}>지우기</button>
              </div>
            {/if}
          </form>
        {/each}
        <div class="row">
          <span class="label">Codex</span>
          <div class="control"><span class="muted">Codex 앱의 ChatGPT 로그인을 씁니다</span></div>
        </div>
        <p class="hint">키는 Windows 자격 증명 관리자에만 저장되고 이 화면에 다시 표시되지 않습니다.</p>
      </section>

      <section>
        <h2>단축키</h2>
        <div class="row">
          <span class="label">클립보드 번역</span>
          <div class="control"><span class="keys">Ctrl+C</span><span class="muted">두 번</span></div>
        </div>
        <div class="row">
          <span class="label">영역 번역</span>
          <div class="control"><HotkeyInput bind:value={settings.region_hotkey} /></div>
        </div>
        <div class="row">
          <span class="label">같은 영역 다시</span>
          <div class="control"><HotkeyInput bind:value={settings.repeat_hotkey} /></div>
        </div>
      </section>

      <section>
        <h2>화면</h2>
        <div class="row">
          <span class="label">테마</span>
          <div class="control">
            <div class="segmented" role="group" aria-label="테마">
              {#each [["system", "시스템"], ["light", "라이트"], ["dark", "다크"]] as [value, name] (value)}
                <button
                  aria-pressed={settings.theme === value}
                  onclick={() => settings && (settings.theme = value as Settings["theme"])}>{name}</button
                >
              {/each}
            </div>
            {#if settings.theme === "system"}<span class="muted">Windows 설정을 따름</span>{/if}
          </div>
        </div>
        <div class="row">
          <span class="label">시작 시 실행</span>
          <div class="control">
            <div class="segmented" role="group" aria-label="Windows 시작 시 실행">
              <button aria-pressed={settings.run_at_login} onclick={() => settings && (settings.run_at_login = true)}>켬</button>
              <button aria-pressed={!settings.run_at_login} onclick={() => settings && (settings.run_at_login = false)}>끔</button>
            </div>
            <span class="muted">Windows에 로그인하면 트레이에서 시작</span>
          </div>
        </div>
      </section>

      <section>
        <h2>번역 창</h2>
        <div class="row">
          <span class="label">새 창</span>
          <div class="control">
            <div class="segmented" role="group" aria-label="새 번역 창">
              <button aria-pressed={settings.pin_new_popups} onclick={() => settings && (settings.pin_new_popups = true)}
                >고정</button
              >
              <button
                aria-pressed={!settings.pin_new_popups}
                onclick={() => settings && (settings.pin_new_popups = false)}>비고정</button
              >
            </div>
            <span class="muted">
              {settings.pin_new_popups ? "Esc나 ✕로만 닫힘" : "바깥을 클릭하면 닫힘"}
            </span>
          </div>
        </div>
        <div class="row">
          <span class="label">글자 크기</span>
          <div class="control stepper">
            <button aria-label="작게" onclick={() => settings && (settings.font_size = step(settings.font_size, -1, 11, 32))}
              >−</button
            >
            <output>{settings.font_size}</output>
            <button aria-label="크게" onclick={() => settings && (settings.font_size = step(settings.font_size, 1, 11, 32))}
              >+</button
            >
          </div>
        </div>
        <div class="row">
          <span class="label">줄 간격</span>
          <div class="control stepper">
            <button
              aria-label="좁게"
              onclick={() => settings && (settings.line_height = step(settings.line_height, -0.1, 1, 2.4, 1))}>−</button
            >
            <output>{settings.line_height.toFixed(1)}</output>
            <button
              aria-label="넓게"
              onclick={() => settings && (settings.line_height = step(settings.line_height, 0.1, 1, 2.4, 1))}>+</button
            >
          </div>
        </div>
        <div class="row">
          <label class="label" for="foreign">한국어 원문</label>
          <div class="control">
            <select id="foreign" bind:value={settings.foreign_language}>
              {#each LANGUAGES as [code, name] (code)}
                <option value={code}>{name}</option>
              {/each}
            </select>
            <span class="muted">로 번역 (외국어 원문은 한국어로)</span>
          </div>
        </div>
      </section>

      <details>
        <summary><h2>고급</h2></summary>
        {#each [["primary", "기본 모델"], ["fallback", "폴백 모델"]] as [slot, name] (slot)}
          {@const choice = choiceFor(slot as Slot)}
          {@const info = choice ? catalog.get(choice.model) : undefined}
          {#if choice && choice.model && (!info || info.params.length > 0)}
            <div class="row">
              <span class="label">{name}</span>
              <div class="control params">
                {#each ["temperature", "top_p"] as param (param)}
                  {#if !info || info.params.includes(param)}
                    {@const fallbackText = info?.param_defaults[param] !== undefined ? `자동(${info.param_defaults[param]})` : "자동"}
                    <label>
                      <span class="muted">{param}</span>
                      <input
                        type="number"
                        step="0.05"
                        min="0"
                        max={param === "top_p" ? 1 : 2}
                        placeholder={fallbackText}
                        value={(param === "temperature" ? choice.temperature : choice.top_p) ?? ""}
                        onchange={(event) => {
                          const value = numberOrNull(event.currentTarget.value);
                          if (param === "temperature") choice.temperature = value;
                          else choice.top_p = value;
                        }}
                      />
                    </label>
                  {/if}
                {/each}
              </div>
            </div>
          {/if}
        {/each}
        <p class="hint">비워 두면 자동입니다. 모델 제작사가 공개한 값이 있으면 그 값을, 없으면 값을 보내지 않아 모델 쪽 기본값을 씁니다. 모델이 받지 않는 값은 칸이 나오지 않습니다.</p>
        <div class="row">
          <span class="label">제한 시간</span>
          <div class="control params">
            <label
              ><span class="muted">첫 글자</span>
              <input type="number" min="1" max="120" bind:value={settings.first_token_timeout_s} /><span class="muted"
                >초</span
              ></label
            >
            <label
              ><span class="muted">응답 멈춤</span>
              <input type="number" min="1" max="300" bind:value={settings.stall_timeout_s} /><span class="muted">초</span
              ></label
            >
          </div>
        </div>
        <div class="row">
          <span class="label">번역 창 크기</span>
          <div class="control params">
            <label
              ><span class="muted">너비</span>
              <input type="number" min="320" max="1600" step="20" bind:value={settings.popup_width} /><span
                class="muted">px</span
              ></label
            >
            <label
              ><span class="muted">최대 높이</span>
              <input type="number" min="160" max="1400" step="20" bind:value={settings.popup_max_height} /><span
                class="muted">px</span
              ></label
            >
          </div>
        </div>
        <div class="row">
          <span class="label">동시 번역</span>
          <div class="control params">
            <label><input type="number" min="1" max="8" bind:value={settings.max_concurrent} /><span class="muted">개</span></label>
          </div>
        </div>
        <div class="row">
          <span class="label">Ctrl+C 두 번 간격</span>
          <div class="control params">
            <label
              ><input type="number" min="200" max="2000" step="50" bind:value={settings.trigger_interval_ms} /><span
                class="muted">ms 안에</span
              ></label
            >
          </div>
        </div>
        <div class="row">
          <span class="label">자동 복사</span>
          <div class="control">
            <div class="segmented" role="group" aria-label="자동 복사">
              <button aria-pressed={!settings.auto_copy} onclick={() => settings && (settings.auto_copy = false)}>끔</button>
              <button aria-pressed={settings.auto_copy} onclick={() => settings && (settings.auto_copy = true)}>켬</button>
            </div>
            <span class="muted">번역이 끝나면 클립보드에 복사</span>
          </div>
        </div>
        <div class="row">
          <span class="label">OpenRouter 업체</span>
          <div class="control">
            <div class="segmented" role="group" aria-label="OpenRouter 업체 고르는 기준">
              {#each [["", "자동"], ["price", "가격"], ["throughput", "처리량"], ["latency", "첫 응답"]] as [value, text] (value)}
                <button
                  aria-pressed={settings.routing.sort === value}
                  onclick={() => settings && (settings.routing.sort = value as typeof settings.routing.sort)}>{text}</button
                >
              {/each}
            </div>
            <span class="muted">{settings.routing.sort === "" ? "OpenRouter가 알아서" : "이 기준으로 고름"}</span>
          </div>
        </div>
        <div class="row">
          <span class="label">정밀도</span>
          <div class="control">
            <div class="segmented" role="group" aria-label="업체의 모델 정밀도">
              {#each [["", "모두"], ["no4bit", "4비트 제외"], ["full", "16비트 이상"]] as [value, text] (value)}
                <button
                  aria-pressed={settings.routing.precision === value}
                  onclick={() =>
                    settings && (settings.routing.precision = value as typeof settings.routing.precision)}>{text}</button
                >
              {/each}
            </div>
            <span class="muted">줄여 돌리는 업체 제외</span>
          </div>
        </div>
        <div class="row">
          <span class="label">데이터</span>
          <div class="control">
            <div class="segmented" role="group" aria-label="데이터를 저장하는 업체">
              <button
                aria-pressed={!settings.routing.no_data_collection}
                onclick={() => settings && (settings.routing.no_data_collection = false)}>모두</button
              >
              <button
                aria-pressed={settings.routing.no_data_collection}
                onclick={() => settings && (settings.routing.no_data_collection = true)}>저장 안 함</button
              >
            </div>
            <span class="muted">글을 저장하는 업체 제외</span>
          </div>
        </div>
        <div class="row">
          <span class="label">업체 고정</span>
          <div class="control">
            <div class="segmented" role="group" aria-label="같은 업체 계속 쓰기">
              <button aria-pressed={settings.routing.sticky} onclick={() => settings && (settings.routing.sticky = true)}
                >켬</button
              >
              <button aria-pressed={!settings.routing.sticky} onclick={() => settings && (settings.routing.sticky = false)}
                >끔</button
              >
            </div>
            <span class="muted">같은 업체로 캐시 유지</span>
          </div>
        </div>
      </details>

      <section>
        <h2>설정 파일</h2>
        <div class="row">
          <span class="label">내보내기</span>
          <div class="control io">
            <div class="segmented" role="group" aria-label="내보낼 내용">
              <button aria-pressed={!exportKeys} onclick={() => (exportKeys = false)}>설정만</button>
              <button aria-pressed={exportKeys} onclick={() => (exportKeys = true)}>API 키 포함</button>
            </div>
            <button class="link" onclick={doExport} disabled={busy || !exportReady}>파일로 저장…</button>
          </div>
        </div>
        {#if exportKeys}
          <div class="row">
            <span class="label">비밀번호</span>
            <div class="control io">
              <input type="password" autocomplete="new-password" placeholder="12자 이상" bind:value={exportPassword} aria-label="키 비밀번호" />
              <input type="password" autocomplete="new-password" placeholder="한 번 더" bind:value={exportPassword2} aria-label="키 비밀번호 확인" />
            </div>
          </div>
          <p class="hint">{exportHint}. 비밀번호는 어디에도 저장하지 않습니다.</p>
        {/if}
        <div class="row">
          <span class="label">가져오기</span>
          <div class="control">
            <button class="link" onclick={pickImport} disabled={busy}>파일 고르기…</button>
          </div>
        </div>
        {#if preview}
          <div class="import">
            <p class="muted">
              {preview.changes.length ? `바뀌는 설정 ${preview.changes.length}개` : "바뀌는 설정이 없습니다"}{preview.has_keys
                ? " · API 키가 들어 있습니다"
                : ""}
            </p>
            {#if preview.changes.length}
              <ul>
                {#each preview.changes as change (change.label)}
                  <li><span class="muted">{change.label}</span> {change.before} → <strong>{change.after}</strong></li>
                {/each}
              </ul>
            {/if}
            {#if preview.has_keys}
              <input
                type="password"
                autocomplete="off"
                placeholder="키 비밀번호"
                bind:value={importPassword}
                aria-label="가져올 키의 비밀번호"
              />
            {/if}
            <div class="import-actions">
              {#if preview.has_keys}
                <button class="primary-button" onclick={() => applyImport(true)} disabled={busy || !importPassword}>
                  키와 함께 가져오기
                </button>
                <button class="link" onclick={() => applyImport(false)} disabled={busy}>설정만 가져오기</button>
              {:else}
                <button class="primary-button" onclick={() => applyImport(false)} disabled={busy}>가져오기</button>
              {/if}
              <button class="link" onclick={() => (preview = null)} disabled={busy}>취소</button>
            </div>
          </div>
        {/if}
      </section>

      <section>
        <h2>버전</h2>
        <div class="row">
          <span class="label">QuickTranslate</span>
          <div class="control io">
            <span>{update?.current ?? ""}</span>
            {#if update?.available}
              <button class="link" onclick={installUpdate} disabled={busy}>{update.available}(으)로 업데이트</button>
            {:else}
              <button class="link" onclick={checkUpdate} disabled={busy}>업데이트 확인</button>
            {/if}
            {#if updateNote}<span class="muted">{updateNote}</span>{/if}
          </div>
        </div>
      </section>
    </div>
  {/if}
  <footer role="status" class:error={status?.error}>{status?.text ?? ""}</footer>
</main>

<style>
  .page {
    flex: 1;
    overflow-y: auto;
    padding: 18px 24px 24px;
  }

  section,
  details {
    padding: 4px 0 14px;
  }

  section + section,
  section + details,
  details + section {
    border-top: 1px solid var(--faint);
    padding-top: 14px;
  }

  h2 {
    margin: 0 0 8px;
    font-size: 12px;
    font-weight: 600;
    color: var(--muted);
    display: inline;
  }

  section > h2 {
    display: block;
  }

  summary {
    cursor: pointer;
    list-style-position: outside;
    margin-left: 14px;
    color: var(--muted);
  }

  details[open] summary {
    margin-bottom: 8px;
  }

  .row {
    display: grid;
    /* label | control | one short action (해제, 지우기), so every control
       ends at the same right edge. */
    grid-template-columns: 112px minmax(0, 1fr) 52px;
    align-items: center;
    gap: 12px;
    min-height: 38px;
    margin: 0;
  }

  .row.sub {
    min-height: 34px;
    margin-bottom: 6px;
  }

  .label {
    color: var(--fg);
  }

  .row.sub .label {
    color: var(--muted);
    padding-left: 10px;
  }

  .control {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 8px;
    min-width: 0;
  }

  /* Rows without an action use the action column too. */
  .row:not(.aligned) > .control:last-child {
    grid-column: 2 / -1;
  }

  .trail {
    white-space: nowrap;
    justify-self: end;
  }

  .control.io {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 8px;
  }

  .control.io input {
    flex: 1 1 140px;
    min-width: 0;
  }

  .link:disabled {
    color: var(--muted);
    cursor: default;
  }

  .import {
    margin: 4px 0 0 124px;
    display: flex;
    flex-direction: column;
    gap: 8px;
  }

  .import p {
    margin: 0;
    font-size: 12px;
  }

  .import ul {
    margin: 0;
    padding: 0;
    list-style: none;
    font-size: 12px;
    display: flex;
    flex-direction: column;
    gap: 2px;
    max-height: 180px;
    overflow-y: auto;
  }

  .import strong {
    font-weight: 600;
  }

  .import-actions {
    display: flex;
    align-items: center;
    gap: 8px;
  }

  .hint {
    margin: 2px 0 8px 124px;
    font-size: 12px;
    color: var(--muted);
  }

  .model {
    flex: 1;
    min-width: 0;
    display: grid;
    grid-template-columns: 1fr auto;
    grid-template-rows: auto auto;
    column-gap: 8px;
    text-align: left;
    padding: 6px 10px;
    border: 1px solid var(--line);
    border-radius: 7px;
    background: transparent;
    cursor: pointer;
  }

  .model:hover {
    background: var(--hover);
  }

  .model-name {
    font-weight: 600;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  /* One line only: centred like the chevron. */
  .model-name.empty {
    grid-row: 1 / 3;
    align-self: center;
    font-weight: 400;
    color: var(--muted);
  }

  .model-meta {
    grid-row: 2;
    font-size: 12px;
    color: var(--muted);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .chevron {
    grid-row: 1 / 3;
    grid-column: 2;
    align-self: center;
    width: 14px;
    height: 14px;
    fill: none;
    stroke: var(--muted);
    stroke-width: 1.6;
    stroke-linecap: round;
    stroke-linejoin: round;
  }

  input[type="password"] {
    flex: 1;
    min-width: 0;
  }

  .keys {
    padding: 1px 7px;
    border: 1px solid var(--line);
    border-radius: 5px;
    font-size: 12px;
  }

  .stepper {
    gap: 0;
  }

  .stepper button {
    width: 28px;
    height: 28px;
    border: 1px solid var(--line);
    background: transparent;
    cursor: pointer;
  }

  .stepper button:first-child {
    border-radius: 6px 0 0 6px;
  }

  .stepper button:last-child {
    border-radius: 0 6px 6px 0;
  }

  .stepper button:hover {
    background: var(--hover);
  }

  .stepper output {
    min-width: 44px;
    height: 28px;
    display: grid;
    place-items: center;
    border-block: 1px solid var(--line);
    font-variant-numeric: tabular-nums;
  }

  .params {
    gap: 14px;
  }

  .params label {
    display: inline-flex;
    align-items: center;
    gap: 6px;
  }

  footer {
    min-height: 28px;
    padding: 5px 24px;
    font-size: 12px;
    color: var(--muted);
    text-align: right;
  }

  footer.error {
    color: var(--danger);
  }
</style>
