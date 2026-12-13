<script lang="ts">
  import { invoke } from "@tauri-apps/api/core";

  let { value = $bindable() }: { value: string } = $props();
  let recording = $state(false);

  // Release the global hotkeys while recording so they reach this field.
  let paused = false;
  $effect(() => {
    if (recording === paused) return;
    paused = recording;
    invoke("shortcuts_pause", { paused });
  });
  let held = $state("");

  const MODIFIERS = ["Control", "Shift", "Alt", "Meta"];

  function keyName(event: KeyboardEvent): string | null {
    const code = event.code;
    if (/^Key[A-Z]$/.test(code)) return code.slice(3);
    if (/^Digit[0-9]$/.test(code)) return code.slice(5);
    if (/^F([1-9]|1[0-9]|2[0-4])$/.test(code)) return code;
    const named: Record<string, string> = {
      Space: "Space",
      Insert: "Insert",
      Delete: "Delete",
      Home: "Home",
      End: "End",
      PageUp: "PageUp",
      PageDown: "PageDown",
      ArrowUp: "Up",
      ArrowDown: "Down",
      ArrowLeft: "Left",
      ArrowRight: "Right",
      Backquote: "Backquote",
      Minus: "Minus",
      Equal: "Equal",
      BracketLeft: "BracketLeft",
      BracketRight: "BracketRight",
      Semicolon: "Semicolon",
      Quote: "Quote",
      Comma: "Comma",
      Period: "Period",
      Slash: "Slash",
      Backslash: "Backslash",
      PrintScreen: "PrintScreen",
      Pause: "Pause",
    };
    return named[code] ?? null;
  }

  function modifiers(event: KeyboardEvent): string[] {
    const list: string[] = [];
    if (event.ctrlKey) list.push("Ctrl");
    if (event.altKey) list.push("Alt");
    if (event.shiftKey) list.push("Shift");
    if (event.metaKey) list.push("Super");
    return list;
  }

  function onKeydown(event: KeyboardEvent) {
    if (!recording) return;
    event.preventDefault();
    event.stopPropagation();
    if (event.key === "Escape" && !event.ctrlKey && !event.altKey && !event.shiftKey) {
      recording = false;
      return;
    }
    const mods = modifiers(event);
    if (MODIFIERS.includes(event.key)) {
      held = mods.join("+");
      return;
    }
    const key = keyName(event);
    if (!key) return;
    // A single plain key would fire while typing; F-keys and Pause stand alone.
    if (mods.length === 0 && !/^F\d+$/.test(key) && key !== "Pause" && key !== "PrintScreen") {
      held = "Ctrl·Alt·Shift 중 하나와 함께";
      return;
    }
    value = [...mods, key].join("+");
    recording = false;
  }
</script>

<button
  type="button"
  class="hotkey"
  class:recording
  aria-label="단축키 바꾸기 (지금 {value})"
  onclick={() => {
    recording = !recording;
    held = "";
  }}
  onkeydown={onKeydown}
  onblur={() => (recording = false)}
>
  {#if recording}
    {held || "새 키를 누르세요 · Esc 취소"}
  {:else}
    {value}
  {/if}
</button>

<style>
  .hotkey {
    min-width: 150px;
    min-height: 28px;
    padding: 3px 10px;
    border: 1px solid var(--line);
    border-radius: 6px;
    background: transparent;
    text-align: left;
    cursor: pointer;
    font-variant-numeric: tabular-nums;
  }

  .hotkey:hover {
    background: var(--hover);
  }

  .recording {
    color: var(--accent);
    border-color: var(--accent);
  }
</style>
