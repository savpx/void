<script lang="ts">
  import { tick } from "svelte";
  import type {
    CategoryInfo,
    ResultsPhase,
    ScanProgress,
    ScanResult,
  } from "./types";
  import ScanRow from "./ScanRow.svelte";
  import { formatBytes, formatCount, formatDuration } from "./format";

  interface Props {
    phase: ResultsPhase;
    categories: CategoryInfo[];
    result: ScanResult | null;
    selected: string[];
    progress: Record<string, ScanProgress>;
    progressCompleted: number;
    progressTotal: number;
    currentCategory: string | null;
    errorText: string;
    locationCount: number;
    onToggle: (id: string) => void;
    onCancel: () => void;
    onRescan: () => void;
    onRetry: () => void;
  }

  let {
    phase,
    categories,
    result,
    selected,
    progress,
    progressCompleted,
    progressTotal,
    currentCategory,
    errorText,
    locationCount,
    onToggle,
    onCancel,
    onRescan,
    onRetry,
  }: Props = $props();

  interface Row {
    category: CategoryInfo;
    bytes: number | null;
    files: number | null;
    skipped: number;
    errors: string[];
    selected: boolean;
    disabled: boolean;
    pending: boolean;
  }

  let rows = $derived.by((): Row[] =>
    categories.map((category) => {
      if (phase === "scanning") {
        const event = progress[category.id];
        return {
          category,
          bytes: event ? event.bytes : null,
          files: event ? event.files : null,
          skipped: 0,
          errors: [],
          selected: false,
          disabled: true,
          pending: !event,
        };
      }

      const item = result?.items.find(
        (candidate) => candidate.category_id === category.id,
      );
      const bytes = item?.bytes ?? 0;
      return {
        category,
        bytes,
        files: item?.files ?? 0,
        skipped: item?.skipped ?? 0,
        errors: item?.errors ?? [],
        selected: selected.includes(category.id),
        disabled: bytes === 0,
        pending: false,
      };
    }),
  );

  let selectedBytes = $derived.by(() => {
    if (!result) {
      return 0;
    }
    return result.items.reduce(
      (sum, item) =>
        selected.includes(item.category_id) ? sum + item.bytes : sum,
      0,
    );
  });

  let totalFiles = $derived.by(() =>
    result ? result.items.reduce((sum, item) => sum + item.files, 0) : 0,
  );

  let empty = $derived(
    phase === "results" && (result?.total_bytes ?? 0) === 0,
  );

  let heroValue = $derived(
    phase === "scanning" ? "—" : formatBytes(selectedBytes),
  );

  let heroSubline = $derived.by(() => {
    if (phase === "scanning") {
      const suffix = currentCategory ? ` · ${currentCategory}` : "";
      return `${Math.min(progressCompleted, progressTotal)} of ${progressTotal} locations${suffix}`;
    }
    if (empty && !result?.cancelled) {
      return "Nothing to clean";
    }
    if (!result) {
      return "";
    }
    return `of ${formatBytes(result.total_bytes)} found · ${formatCount(totalFiles)} files · ${formatDuration(result.duration_ms)}`;
  });

  let progressPercent = $derived(
    progressTotal > 0
      ? Math.min(100, Math.max(0, (progressCompleted / progressTotal) * 100))
      : 0,
  );

  let progressText = $derived(
    `${Math.min(progressCompleted, progressTotal)} of ${progressTotal} locations scanned${
      currentCategory ? `, now ${currentCategory}` : ""
    }`,
  );

  let cancelButton = $state<HTMLButtonElement>();
  let rescanButton = $state<HTMLButtonElement>();
  let retryButton = $state<HTMLButtonElement>();
  let list = $state<HTMLDivElement>();

  function isTypingTarget(target: Element | null): boolean {
    if (!(target instanceof HTMLElement)) {
      return false;
    }
    if (target.isContentEditable || target.tagName === "TEXTAREA") {
      return true;
    }
    if (target.tagName !== "INPUT") {
      return false;
    }
    const type = (target as HTMLInputElement).type;
    return ![
      "checkbox",
      "radio",
      "button",
      "submit",
      "reset",
      "file",
      "range",
      "color",
    ].includes(type);
  }

  function focusIfIdle(element: HTMLElement | null | undefined) {
    if (!element || isTypingTarget(document.activeElement)) {
      return;
    }
    element.focus();
  }

  $effect(() => {
    const nextPhase = phase;
    void tick().then(() => {
      if (phase !== nextPhase) {
        return;
      }
      if (nextPhase === "scanning") {
        focusIfIdle(cancelButton);
      } else if (nextPhase === "results") {
        const firstEnabled = list?.querySelector<HTMLInputElement>(
          ".check:not(:disabled)",
        );
        focusIfIdle(firstEnabled ?? rescanButton);
      } else if (nextPhase === "failed") {
        focusIfIdle(retryButton);
      }
    });
  });
</script>

<main class="frame">
  <header class="head">
    <div class="head-inner">
      <h1 class="wordmark" aria-label="Void">V<span class="wordmark-dim">O</span>ID</h1>
      <span class="locations">· {locationCount} locations</span>
      {#if phase === "scanning"}
        <span class="state">scanning</span>
      {/if}
    </div>
  </header>

  <div class="body">
    {#if phase === "failed"}
      <section class="failure" role="alert">
        <h2>SCAN FAILED</h2>
        <p>{errorText}</p>
        <button
          class="secondary"
          type="button"
          bind:this={retryButton}
          onclick={onRetry}
        >
          TRY AGAIN
        </button>
      </section>
    {:else}
      <section class="hero" aria-label="Scan summary">
        <p class="hero-label">
          {phase === "scanning" ? "SCANNING" : "SELECTED"}
        </p>
        <output
          class="hero-value"
          class:pending={phase === "scanning"}
          aria-live="polite"
          aria-atomic="true">{heroValue}</output
        >
        <p class="hero-subline">{heroSubline}</p>
        {#if phase === "results" && result?.cancelled}
          <p class="hero-note">scan cancelled</p>
        {/if}
        {#if phase === "scanning"}
          <div
            class="progress"
            role="progressbar"
            aria-label="Scan progress"
            aria-valuemin="0"
            aria-valuemax={progressTotal}
            aria-valuenow={Math.min(progressCompleted, progressTotal)}
            aria-valuetext={progressText}
          >
            <span class="progress-fill" style="width: {progressPercent}%"></span>
          </div>
        {/if}
      </section>

      <div
        class="list"
        role="group"
        aria-label="Cleanup categories"
        aria-busy={phase === "scanning"}
        bind:this={list}
      >
        <div class="columns" aria-hidden="true">
          <span></span>
          <span></span>
          <span>LOCATION</span>
          <span class="col-size">SIZE</span>
          <span class="col-risk">RISK</span>
        </div>

        {#each rows as row (row.category.id)}
          <ScanRow
            category={row.category}
            bytes={row.bytes}
            files={row.files}
            skipped={row.skipped}
            errors={row.errors}
            selected={row.selected}
            disabled={row.disabled}
            pending={row.pending}
            onToggle={onToggle}
          />
        {/each}
      </div>
    {/if}
  </div>

  {#if phase !== "failed"}
    <footer class="foot">
      <div class="foot-inner">
        {#if phase === "scanning"}
          <p class="hint"><span class="key">esc</span> <span class="act">cancel</span></p>
          <div class="actions">
            <button
              class="secondary"
              type="button"
              bind:this={cancelButton}
              onclick={onCancel}
            >
              CANCEL
            </button>
          </div>
        {:else}
          <p class="hint"><span class="key">space</span> <span class="act">toggle</span></p>
          <div class="actions">
            <button
              class="secondary"
              type="button"
              bind:this={rescanButton}
              onclick={onRescan}
            >
              RESCAN
            </button>
            <span class="primary-wrap" title="Cleaning is not wired yet">
              <button
                class="primary"
                type="button"
                disabled
                title="Cleaning is not wired yet"
                aria-describedby="clean-not-wired"
              >
                <span aria-hidden="true">&gt;</span> FREE {formatBytes(selectedBytes)}
              </button>
              <span id="clean-not-wired" class="visually-hidden">
                Cleaning is not wired yet
              </span>
            </span>
          </div>
        {/if}
      </div>
    </footer>
  {/if}
</main>

<style>
  .frame {
    --frame-inset: 24px;
    height: 100%;
    display: flex;
    flex-direction: column;
    background: var(--bg);
  }

  .head {
    flex: none;
    height: 44px;
    border-bottom: 1px solid var(--line);
  }

  .head-inner,
  .foot-inner {
    width: 100%;
    max-width: 1040px;
    height: 100%;
    margin: 0 auto;
    padding: 0 var(--frame-inset);
    display: flex;
    align-items: center;
  }

  .wordmark {
    margin: 0;
    font-size: 22px;
    line-height: 1;
    font-weight: 400;
    letter-spacing: -0.02em;
    color: var(--fg);
    white-space: nowrap;
  }

  .wordmark-dim {
    color: var(--ink-45);
  }

  .locations {
    margin-left: 8px;
    font-size: 11px;
    line-height: 14px;
    letter-spacing: 0.06em;
    color: var(--ink-50);
    white-space: nowrap;
  }

  .state {
    margin-left: auto;
    font-size: 11px;
    line-height: 14px;
    letter-spacing: 0.08em;
    color: var(--accent);
  }

  .body {
    flex: 1;
    min-height: 0;
    width: 100%;
    max-width: 1040px;
    margin: 0 auto;
    padding: 0 var(--frame-inset);
    display: flex;
    flex-direction: column;
  }

  .hero {
    flex: none;
    padding: 22px 0 16px;
  }

  .hero-label {
    margin: 0;
    font-size: 11px;
    line-height: 14px;
    letter-spacing: 0.14em;
    color: var(--accent);
  }

  .hero-value {
    display: block;
    margin-top: 6px;
    font-size: 44px;
    line-height: 1;
    letter-spacing: -0.02em;
    color: var(--fg);
    white-space: nowrap;
  }

  .hero-value.pending {
    color: var(--ink-45);
  }

  .hero-subline {
    margin: 8px 0 0;
    font-size: 11px;
    line-height: 14px;
    color: var(--ink-50);
  }

  .hero-note {
    margin: 6px 0 0;
    font-size: 11px;
    line-height: 14px;
    color: var(--ink-45);
  }

  .progress {
    height: 2px;
    margin-top: 12px;
    background: rgba(255, 255, 255, 0.12);
  }

  .progress-fill {
    display: block;
    height: 100%;
    background: var(--accent);
  }

  .list {
    flex: 1;
    min-height: 0;
    overflow-y: auto;
    overflow-x: hidden;
    scrollbar-gutter: stable;
  }

  .list::-webkit-scrollbar {
    width: 8px;
  }

  .list::-webkit-scrollbar-track {
    background: transparent;
  }

  .list::-webkit-scrollbar-thumb {
    background: rgba(255, 255, 255, 0.18);
  }

  .list::-webkit-scrollbar-button {
    display: none;
    width: 0;
    height: 0;
  }

  .list::-webkit-scrollbar-corner {
    background: transparent;
  }

  .columns {
    position: sticky;
    top: 0;
    z-index: 1;
    display: grid;
    grid-template-columns: 2px 16px minmax(0, 1fr) 88px 72px;
    column-gap: 14px;
    align-items: center;
    height: 22px;
    border-bottom: 1px solid var(--line);
    background: var(--bg);
    font-size: 11px;
    line-height: 14px;
    letter-spacing: 0.14em;
    color: var(--ink-50);
  }

  .col-size,
  .col-risk {
    text-align: right;
  }

  .foot {
    flex: none;
    height: 55px;
    border-top: 1px solid var(--line);
  }

  .hint {
    margin: 0;
    font-size: 11px;
    line-height: 14px;
    letter-spacing: 0.06em;
    white-space: nowrap;
  }

  .hint .key {
    color: var(--ink-70);
  }

  .hint .act {
    color: var(--ink-45);
  }

  .actions {
    margin-left: auto;
    display: flex;
    align-items: center;
    gap: 8px;
  }

  .secondary,
  .primary {
    height: 30px;
    font: inherit;
    font-size: 11px;
    line-height: 1;
    letter-spacing: 0.08em;
    text-transform: uppercase;
    border-radius: 0;
  }

  .secondary {
    padding: 0 12px;
    color: var(--ink-80);
    background: transparent;
    border: 1px solid var(--line-control);
    cursor: pointer;
  }

  .secondary:hover {
    background: rgba(255, 255, 255, 0.06);
  }

  .secondary:active {
    background: rgba(255, 255, 255, 0.09);
  }

  .secondary:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: 3px;
  }

  .primary-wrap {
    display: flex;
  }

  .primary {
    width: 168px;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    gap: 8px;
    padding: 0 14px;
    color: var(--ink-35);
    background: rgba(255, 255, 255, 0.05);
    border: 1px solid var(--line);
    cursor: default;
    pointer-events: none;
  }

  .visually-hidden {
    position: absolute;
    width: 1px;
    height: 1px;
    padding: 0;
    margin: -1px;
    overflow: hidden;
    clip: rect(0 0 0 0);
    clip-path: inset(50%);
    white-space: nowrap;
    border: 0;
  }

  .failure {
    margin-top: 56px;
    padding: 2px 0 2px 22px;
    max-width: 720px;
    border-left: 2px solid var(--line-control);
  }

  .failure h2 {
    margin: 0;
    font-size: 22px;
    line-height: 1.2;
    font-weight: 400;
    letter-spacing: 0.02em;
    color: var(--fg);
  }

  .failure p {
    margin: 12px 0 0;
    font-size: 11px;
    line-height: 18px;
    color: var(--ink-50);
    overflow-wrap: anywhere;
    white-space: pre-wrap;
  }

  .failure .secondary {
    margin-top: 20px;
  }

  @media (max-width: 899px) {
    .frame {
      --frame-inset: 16px;
    }
  }
</style>
