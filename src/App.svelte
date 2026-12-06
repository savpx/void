<script lang="ts">
  import { onMount } from "svelte";
  import { invoke } from "@tauri-apps/api/core";
  import { listen, type UnlistenFn } from "@tauri-apps/api/event";
  import { version } from "../package.json";
  import ResultsFrame from "./lib/ResultsFrame.svelte";
  import { DEFAULT_CATEGORY_COUNT } from "./lib/types";
  import type {
    CategoryInfo,
    ResultsPhase,
    ScanProgress,
    ScanResult,
  } from "./lib/types";

  type Phase = "idle" | ResultsPhase;

  let button = $state<HTMLButtonElement>();
  let phase = $state<Phase>("idle");
  let categories = $state<CategoryInfo[]>([]);
  let result = $state<ScanResult | null>(null);
  let errorText = $state("");
  let selected = $state<string[]>([]);
  let progress = $state<Record<string, ScanProgress>>({});
  let progressCompleted = $state(0);
  let progressTotal = $state(DEFAULT_CATEGORY_COUNT);
  let progressCategoryId = $state<string | null>(null);

  let locationCount = $derived(categories.length || DEFAULT_CATEGORY_COUNT);
  let currentCategory = $derived(
    progressCategoryId === null
      ? null
      : (categories.find((category) => category.id === progressCategoryId)?.name ?? null),
  );

  async function loadCategories() {
    try {
      categories = await invoke<CategoryInfo[]>("categories");
    } catch {
      // A scan start retries and surfaces the error in the failure panel.
    }
  }

  function finishScan(scanResult: ScanResult) {
    result = scanResult;
    selected = scanResult.items
      .filter(
        (item) =>
          item.bytes > 0 &&
          categories.find((category) => category.id === item.category_id)
            ?.default_selected === true,
      )
      .map((item) => item.category_id);
    phase = "results";
  }

  async function startScan() {
    if (phase === "scanning") {
      return;
    }

    errorText = "";
    result = null;
    selected = [];
    progress = {};
    progressCompleted = 0;
    progressCategoryId = null;
    progressTotal = categories.length || DEFAULT_CATEGORY_COUNT;
    phase = "scanning";

    try {
      if (categories.length === 0) {
        categories = await invoke<CategoryInfo[]>("categories");
        progressTotal = categories.length || DEFAULT_CATEGORY_COUNT;
      }
      const scanResult = await invoke<ScanResult>("scan");
      finishScan(scanResult);
    } catch (error) {
      errorText = describeError(error);
      phase = "failed";
    }
  }

  function describeError(error: unknown): string {
    if (typeof error === "string") {
      return error;
    }
    if (error instanceof Error) {
      return error.message;
    }
    return String(error);
  }

  function toggleRow(id: string) {
    if (phase !== "results") {
      return;
    }
    const item = result?.items.find((candidate) => candidate.category_id === id);
    if (!item || item.bytes === 0) {
      return;
    }
    selected = selected.includes(id)
      ? selected.filter((candidate) => candidate !== id)
      : [...selected, id];
  }

  async function cancelScan() {
    if (phase !== "scanning") {
      return;
    }
    try {
      await invoke("cancel_scan");
    } catch {
      // The scan result still arrives with the cancellation state.
    }
  }

  function onKeyDown(event: KeyboardEvent) {
    document.documentElement.classList.add("kb");

    if (event.key === "Escape" && phase === "scanning") {
      event.preventDefault();
      void cancelScan();
      return;
    }

    if (
      event.key === "Enter" &&
      phase === "idle" &&
      document.activeElement === document.body
    ) {
      event.preventDefault();
      button?.focus();
      void startScan();
    }
  }

  function onPointerDown() {
    document.documentElement.classList.remove("kb");
  }

  onMount(() => {
    button?.focus();
    void loadCategories();

    let disposed = false;
    let unlisten: UnlistenFn | undefined;

    void listen<ScanProgress>("scan://progress", (event) => {
      if (phase !== "scanning") {
        return;
      }
      const payload = event.payload;
      progress = { ...progress, [payload.category_id]: payload };
      progressCompleted = payload.completed;
      progressTotal = payload.total || progressTotal;
      progressCategoryId = payload.category_id;
    })
      .then((stop) => {
        if (disposed) {
          stop();
        } else {
          unlisten = stop;
        }
      })
      .catch(() => {
        // Running outside Tauri: the scan itself will report the failure.
      });

    window.addEventListener("keydown", onKeyDown, true);
    window.addEventListener("pointerdown", onPointerDown, true);

    return () => {
      disposed = true;
      unlisten?.();
      window.removeEventListener("keydown", onKeyDown, true);
      window.removeEventListener("pointerdown", onPointerDown, true);
      document.documentElement.classList.remove("kb");
    };
  });
</script>

{#if phase === "idle"}
  <main class="stage">
    <div class="idle">
      <h1 class="wordmark" aria-label="Void">V<span class="wordmark-dim">O</span>ID</h1>
      <div class="bar" aria-hidden="true"></div>

      <p class="status" aria-live="polite" aria-atomic="true">
        <span class="version">v{version}</span><span class="sep">{" · "}</span><span class="locations">{locationCount} LOCATIONS</span><span class="sep">{" · "}</span><span class="scanonly">SCAN ONLY</span>
      </p>

      <button
        class="scan"
        type="button"
        aria-label="Scan for reclaimable space"
        bind:this={button}
        onclick={() => void startScan()}
      >
        <span class="prompt" aria-hidden="true">&gt;</span>
        <span class="action">scan</span>
        <span class="hint">click or enter</span>
      </button>
    </div>

    <p class="footer"><span class="key">ENTER</span> <span class="act">SCAN</span></p>
  </main>
{:else}
  <ResultsFrame
    {phase}
    {categories}
    {result}
    {selected}
    {progress}
    {progressCompleted}
    {progressTotal}
    {currentCategory}
    {errorText}
    {locationCount}
    onToggle={toggleRow}
    onCancel={() => void cancelScan()}
    onRescan={() => void startScan()}
    onRetry={() => void startScan()}
  />
{/if}

<style>
  .stage {
    position: relative;
    height: 100%;
    display: flex;
    align-items: center;
    justify-content: center;
  }

  .idle {
    display: flex;
    flex-direction: column;
    align-items: center;
    margin-bottom: var(--lift);
  }

  .wordmark {
    margin: 0;
    font-size: var(--wordmark-size);
    line-height: 1;
    font-weight: 400;
    letter-spacing: -0.02em;
    color: var(--fg);
    white-space: nowrap;
    user-select: none;
  }

  .wordmark-dim {
    color: var(--ink-45);
  }

  .bar {
    width: var(--bar-width);
    height: 2px;
    margin-top: var(--bar-gap);
    background: var(--accent);
  }

  .status {
    margin: 10px 0 0;
    font-size: 11px;
    line-height: 14px;
    letter-spacing: 0.12em;
    color: var(--ink-55);
    white-space: nowrap;
  }

  .version {
    color: var(--ink-55);
  }

  .sep {
    color: var(--ink-50);
  }

  .locations {
    color: var(--accent);
  }

  .scanonly {
    color: var(--ink-45);
  }

  .scan {
    margin-top: 36px;
    width: var(--panel-width);
    height: var(--panel-height);
    display: flex;
    align-items: center;
    padding: 0 var(--inset) 0 calc(var(--inset) - 2px);
    font: inherit;
    font-size: var(--panel-font);
    line-height: 1;
    font-weight: 400;
    color: var(--fg);
    background: var(--surface);
    border: 0;
    border-left: 2px solid var(--accent);
    text-align: left;
    cursor: pointer;
  }

  .prompt {
    color: var(--accent);
  }

  .action {
    margin-left: var(--panel-gap);
  }

  .hint {
    margin-left: auto;
    font-size: 11px;
    line-height: 14px;
    letter-spacing: normal;
    color: var(--ink-50);
    white-space: nowrap;
  }

  .scan:hover {
    background: var(--surface-hover);
  }

  .scan:hover .hint {
    color: var(--ink-55);
  }

  .scan:focus {
    outline: none;
    outline-width: 0;
  }

  :global(html.kb) .scan:focus {
    outline: 2px solid var(--accent);
    outline-offset: 3px;
  }

  .scan:active {
    background: var(--surface-active);
  }

  .scan:active .prompt {
    transform: translateX(2px);
  }

  .footer {
    position: absolute;
    left: var(--inset);
    bottom: var(--inset);
    margin: 0;
    font-size: 11px;
    line-height: 14px;
    letter-spacing: 0.08em;
    text-transform: uppercase;
    white-space: nowrap;
  }

  .footer .key {
    color: var(--ink-55);
  }

  .footer .act {
    color: var(--ink-50);
  }
</style>
