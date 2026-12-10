<script lang="ts">
  import { onMount } from "svelte";
  import { invoke } from "@tauri-apps/api/core";
  import { listen, type UnlistenFn } from "@tauri-apps/api/event";
  import { version } from "../package.json";
  import ResultsFrame from "./lib/ResultsFrame.svelte";
  import SettingsDialog from "./lib/SettingsDialog.svelte";
  import PermanentDeleteWarning from "./lib/PermanentDeleteWarning.svelte";
  import {
    DEFAULT_CATEGORY_COUNT,
    DEFAULT_SETTINGS,
    type AutostartStatus,
    type Settings,
  } from "./lib/types";
  import { loadSettings, saveSettings } from "./lib/settings";
  import { loadAutostart, saveAutostart } from "./lib/autostart";
  import type {
    CategoryInfo,
    CleanProgress,
    CleanRequest,
    CleanResult,
    RecycleBinUpdate,
    ResultsPhase,
    ScanItem,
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
  let binTimedOut = $state(false);
  let pendingBinUpdate = $state<RecycleBinUpdate | null>(null);
  let binTimer: ReturnType<typeof setTimeout> | undefined;
  let dryRun = $state(false);
  let dryRunTouched = $state(false);
  let cleanResult = $state<CleanResult | null>(null);
  let cleanProgress = $state<CleanProgress | null>(null);
  let cleanError = $state("");
  let settings = $state<Settings>({ ...DEFAULT_SETTINGS });
  let settingsOpen = $state(false);
  let settingsError = $state("");
  let autostart = $state<AutostartStatus | null>(null);
  let autostartReadFailed = $state(false);
  let autostartError = $state("");
  /** Bumped by every autostart read and write; only the newest one lands. */
  let autostartGeneration = 0;
  /** True while a registry write is in flight, which blocks a refresh. */
  let autostartBusy = false;
  /** True once `get_settings` resolved or failed; defaults count as loaded. */
  let settingsReady = $state(false);
  /** True when the settings file could not be read; cleaning is blocked. */
  let settingsLoadFailed = $state(false);
  /**
   * Bumped by every save, so a settings read that started earlier cannot
   * overwrite what the user just saved.
   */
  let settingsGeneration = 0;
  /** The one-time permanent-delete warning, shown before the confirmation. */
  let permanentWarningOpen = $state(false);
  let permanentAckBusy = $state(false);
  let permanentAckError = $state("");
  /** Resolves the pending clean confirmation once the warning is answered. */
  let confirmResolver: ((allowed: boolean) => void) | null = null;

  let locationCount = $derived(categories.length || DEFAULT_CATEGORY_COUNT);
  let currentCategory = $derived(
    progressCategoryId === null
      ? null
      : (categories.find((category) => category.id === progressCategoryId)?.name ?? null),
  );
  /** Selected categories that a real clean would delete permanently. */
  let warningCategories = $derived.by(() =>
    categories.filter((category) => {
      if (!category.permanent_safe || !selected.includes(category.id)) {
        return false;
      }
      const item = result?.items.find(
        (candidate) => candidate.category_id === category.id,
      );
      return (item?.files ?? 0) > 0;
    }),
  );

  async function loadCategories() {
    try {
      categories = await invoke<CategoryInfo[]>("categories");
    } catch {
      // A scan start retries and surfaces the error in the failure panel.
    }
  }

  function withBinItem(base: ScanResult, item: ScanItem): ScanResult {
    const items = base.items.map((candidate) =>
      candidate.category_id === "recycle_bin" ? item : candidate,
    );
    return {
      ...base,
      items,
      total_bytes: items.reduce((sum, candidate) => sum + candidate.bytes, 0),
    };
  }

  function applyBinUpdate(update: RecycleBinUpdate) {
    if (result && result.scanned_at_ms !== update.scanned_at_ms) {
      // A late update from an older scan is never applied to this one.
      return;
    }
    if (!result) {
      pendingBinUpdate = update;
      return;
    }
    if (binTimedOut) {
      // The 5 s timeout is authoritative: a result after it is discarded.
      return;
    }
    result = withBinItem(result, update.item);
    pendingBinUpdate = null;
    binTimedOut = false;
    clearBinTimeout();
  }

  function finishScan(scanResult: ScanResult) {
    if (
      pendingBinUpdate &&
      pendingBinUpdate.scanned_at_ms === scanResult.scanned_at_ms
    ) {
      scanResult = withBinItem(scanResult, pendingBinUpdate.item);
      pendingBinUpdate = null;
      binTimedOut = false;
      clearBinTimeout();
    }
    result = scanResult;
    selected = scanResult.items
      .filter(
        (item) =>
          item.bytes > 0 &&
          categories.find((category) => category.id === item.category_id)
            ?.default_selected === true,
      )
      .map((item) => item.category_id);
    if (
      scanResult.items.some(
        (item) => item.category_id === "recycle_bin" && item.pending,
      )
    ) {
      binTimedOut = false;
      scheduleBinTimeout(scanResult.scanned_at_ms);
    } else {
      clearBinTimeout();
      binTimedOut = false;
    }
    cleanResult = null;
    cleanProgress = null;
    cleanError = "";
    phase = "results";
  }

  function clearBinTimeout() {
    if (binTimer !== undefined) {
      clearTimeout(binTimer);
      binTimer = undefined;
    }
  }

  function scheduleBinTimeout(scannedAtMs: number) {
    clearBinTimeout();
    binTimer = setTimeout(() => {
      binTimedOut = true;
      binTimer = undefined;
      // Tell the backend to discard this scan's probe result and write the
      // diagnostic NOTE. The local flag above is the final guard.
      void invoke("scan_bin_timeout", { scannedAtMs }).catch(() => {});
    }, 5000);
  }

  async function startScan() {
    if (phase === "scanning" || phase === "cleaning") {
      return;
    }

    errorText = "";
    result = null;
    selected = [];
    progress = {};
    progressCompleted = 0;
    progressCategoryId = null;
    progressTotal = categories.length || DEFAULT_CATEGORY_COUNT;
    binTimedOut = false;
    pendingBinUpdate = null;
    clearBinTimeout();
    cleanResult = null;
    cleanProgress = null;
    cleanError = "";
    phase = "scanning";

    try {
      if (categories.length === 0) {
        categories = await invoke<CategoryInfo[]>("categories");
        progressTotal = categories.length || DEFAULT_CATEGORY_COUNT;
      }
      const scanResult = await invoke<ScanResult>("scan");
      finishScan(scanResult);
    } catch (error) {
      clearBinTimeout();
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

  function openSettings() {
    settingsError = "";
    autostartError = "";
    settingsOpen = true;
    // The row follows the registry, so re-read it on open. A write in flight
    // owns the value, and the generation guard drops a read that loses a race.
    if (!autostartBusy) {
      void refreshAutostart();
    }
  }

  async function refreshAutostart() {
    // Every read and write takes a generation, so a read that resolves late
    // cannot overwrite a newer toggle.
    const generation = ++autostartGeneration;
    autostartReadFailed = false;
    try {
      const status = await loadAutostart();
      if (generation === autostartGeneration) {
        autostart = status;
      }
    } catch {
      if (generation === autostartGeneration) {
        // An unreadable state is unknown, so the dialog says so instead of "Off".
        autostart = null;
        autostartReadFailed = true;
      }
    }
  }

  async function changeAutostart(enabled: boolean) {
    autostartError = "";
    const generation = ++autostartGeneration;
    autostartBusy = true;
    try {
      const status = await saveAutostart(enabled);
      if (generation === autostartGeneration) {
        autostart = status;
        // A finished write is a known state even if the earlier read failed.
        autostartReadFailed = false;
      }
    } catch (error) {
      if (generation === autostartGeneration) {
        autostartError = describeError(error);
      }
      throw error;
    } finally {
      autostartBusy = false;
    }
  }

  async function saveUserSettings(next: Settings) {
    settingsError = "";
    try {
      await saveSettings(next);
      // Any settings read that started before this save is now stale.
      settingsGeneration += 1;
      settings = next;
      settingsLoadFailed = false;
      // A save must never relabel a run that already started, finished or is
      // running; idle and the results screen both seed the next run.
      if (!dryRunTouched && (phase === "idle" || phase === "results")) {
        dryRun = next.dry_run_default;
      }
      settingsOpen = false;
    } catch (error) {
      settingsError = describeError(error);
      throw error;
    }
  }

  /**
   * A real clean may open its confirmation dialog only after the one-time
   * warning about permanent deletion is acknowledged and saved.
   */
  function needsPermanentWarning(): boolean {
    return (
      !dryRun &&
      !settingsLoadFailed &&
      settings.permanent_delete_regenerable &&
      !settings.permanent_delete_ack &&
      warningCategories.length > 0
    );
  }

  async function requestCleanConfirm(): Promise<boolean> {
    // Re-read the file before showing the confirmation: the tags must promise
    // exactly what the backend will do, and an external edit must win. This is
    // also the retry after a failed read. A failed read blocks the clean and
    // shows the error instead of guessing.
    try {
      const fresh = await loadSettings();
      settingsGeneration += 1;
      settings = fresh;
      settingsReady = true;
      settingsLoadFailed = false;
    } catch {
      settingsLoadFailed = true;
      return false;
    }
    if (!needsPermanentWarning()) {
      return true;
    }
    permanentAckError = "";
    permanentWarningOpen = true;
    return new Promise<boolean>((resolve) => {
      confirmResolver = resolve;
    });
  }

  function finishPermanentWarning(allowed: boolean) {
    permanentWarningOpen = false;
    const resolve = confirmResolver;
    confirmResolver = null;
    resolve?.(allowed);
  }

  async function acknowledgePermanentDelete() {
    if (permanentAckBusy) {
      return;
    }
    permanentAckBusy = true;
    permanentAckError = "";
    try {
      // The command reloads the file and changes only the acknowledgement, so
      // a stale or partial snapshot can never overwrite another setting. It
      // saves before the clean starts; a failure keeps the warning open.
      const acknowledged = await invoke<Settings>(
        "acknowledge_permanent_delete",
      );
      settingsGeneration += 1;
      settings = acknowledged;
      settingsLoadFailed = false;
      finishPermanentWarning(true);
    } catch (error) {
      permanentAckError = describeError(error);
    } finally {
      permanentAckBusy = false;
    }
  }

  function toggleRow(id: string) {
    if (phase !== "results") {
      return;
    }
    const item = result?.items.find((candidate) => candidate.category_id === id);
    if (!item || item.bytes === 0) {
      return;
    }

    if (id === "recycle_bin") {
      selected = selected.includes(id) ? [] : ["recycle_bin"];
      return;
    }

    // The bin is mutually exclusive with every moveable category. This branch
    // is defensive as well: the UI locks the other rows while the bin is on.
    if (selected.includes("recycle_bin")) {
      selected = [id];
      return;
    }

    selected = selected.includes(id)
      ? selected.filter((candidate) => candidate !== id)
      : [...selected, id];
  }

  async function confirmClean() {
    if (phase !== "results" && phase !== "clean-failed") {
      return;
    }
    if (selected.length === 0) {
      return;
    }

    const request: CleanRequest = {
      category_ids: [...selected],
      dry_run: dryRun,
      confirmed: !dryRun,
      permanent_delete_regenerable: settings.permanent_delete_regenerable,
    };

    cleanError = "";
    cleanResult = null;
    cleanProgress = null;
    phase = "cleaning";

    try {
      const outcome = await invoke<CleanResult>("clean", { request });
      cleanResult = outcome;
      phase = "summary";
    } catch (error) {
      cleanError = describeError(error);
      phase = "clean-failed";
    }
  }

  function backToResults() {
    if (phase !== "summary") {
      return;
    }
    cleanResult = null;
    cleanProgress = null;
    cleanError = "";
    phase = "results";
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

    // A modal dialog owns Escape and Enter while it is open. Without this,
    // closing the settings dialog during a scan would also cancel the scan.
    if (document.querySelector("dialog[open]")) {
      return;
    }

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
    void refreshAutostart();
    const loadGeneration = settingsGeneration;
    void loadSettings()
      .then((loaded) => {
        // The dialog may open now even if the read is stale: the save that
        // superseded it already supplied the values below.
        settingsReady = true;
        // A save that finished first wins over this older read.
        if (settingsGeneration !== loadGeneration) {
          return;
        }
        settings = loaded;
        settingsLoadFailed = false;
        // A switch the user already touched is their explicit choice, and a
        // read that arrives after a run started must not relabel it.
        if (!dryRunTouched && (phase === "idle" || phase === "results")) {
          dryRun = loaded.dry_run_default;
        }
      })
      .catch(() => {
        // The settings could not be read. Cleaning stays blocked until a
        // successful read or save, so no clean can turn permanent unannounced.
        settingsReady = true;
        settingsLoadFailed = true;
      });

    let disposed = false;
    let unlistenScan: UnlistenFn | undefined;
    let unlistenBin: UnlistenFn | undefined;
    let unlistenClean: UnlistenFn | undefined;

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
          unlistenScan = stop;
        }
      })
      .catch(() => {
        // Running outside Tauri: the scan itself will report the failure.
      });

    void listen<RecycleBinUpdate>("scan://recycle-bin", (event) => {
      applyBinUpdate(event.payload);
    })
      .then((stop) => {
        if (disposed) {
          stop();
        } else {
          unlistenBin = stop;
        }
      })
      .catch(() => {
        // A missing event channel leaves the row pending and then "not measured".
      });

    void listen<CleanProgress>("clean://progress", (event) => {
      if (phase !== "cleaning") {
        return;
      }
      cleanProgress = event.payload;
    })
      .then((stop) => {
        if (disposed) {
          stop();
        } else {
          unlistenClean = stop;
        }
      })
      .catch(() => {
        // Running outside Tauri: clean itself will report the failure.
      });

    window.addEventListener("keydown", onKeyDown, true);
    window.addEventListener("pointerdown", onPointerDown, true);

    return () => {
      disposed = true;
      clearBinTimeout();
      unlistenScan?.();
      unlistenBin?.();
      unlistenClean?.();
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
        <span class="version">v{version}</span><span class="sep">{" · "}</span><span class="locations">{locationCount} LOCATIONS</span><span class="sep">{" · "}</span><span class="ready">CLEANER READY</span>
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

    <div class="footer">
      <p class="hint">
        <span class="key">ENTER</span> <span class="act">SCAN</span>
      </p>
      <button
        class="settings"
        type="button"
        disabled={!settingsReady}
        onclick={openSettings}
      >
        SETTINGS
      </button>
    </div>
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
    currentCategoryId={progressCategoryId}
    {binTimedOut}
    {errorText}
    {locationCount}
    {dryRun}
    {settingsReady}
    settingsBlocked={settingsLoadFailed}
    permanentRegenerable={settingsReady &&
      !settingsLoadFailed &&
      settings.permanent_delete_regenerable}
    {cleanResult}
    {cleanProgress}
    {cleanError}
    onToggle={toggleRow}
    onCancel={() => void cancelScan()}
    onRescan={() => void startScan()}
    onRetry={() => void startScan()}
    onToggleDryRun={() => {
      if (phase === "results") {
        dryRun = !dryRun;
        dryRunTouched = true;
      }
    }}
    onRequestConfirm={requestCleanConfirm}
    onConfirmClean={() => void confirmClean()}
    onBackToResults={backToResults}
    onOpenSettings={openSettings}
  />
{/if}

<PermanentDeleteWarning
  open={permanentWarningOpen}
  categories={warningCategories.map((category) => category.name)}
  busy={permanentAckBusy}
  error={permanentAckError}
  onConfirm={() => void acknowledgePermanentDelete()}
  onCancel={() => finishPermanentWarning(false)}
  onClosed={() => {
    permanentWarningOpen = false;
  }}
/>

<SettingsDialog
  open={settingsOpen}
  {settings}
  {autostart}
  {autostartReadFailed}
  ready={settingsReady}
  blocked={settingsLoadFailed}
  error={settingsError}
  {autostartError}
  onSave={saveUserSettings}
  onAutostart={changeAutostart}
  onClose={() => {
    settingsOpen = false;
    settingsError = "";
  }}
  onClosed={() => {
    settingsOpen = false;
  }}
/>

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

  .ready {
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
    right: var(--inset);
    bottom: var(--inset);
    margin: 0;
    display: flex;
    align-items: baseline;
    justify-content: space-between;
    gap: 16px;
    font-size: 11px;
    line-height: 14px;
    letter-spacing: 0.08em;
    text-transform: uppercase;
    white-space: nowrap;
  }

  .footer .hint {
    margin: 0;
    letter-spacing: inherit;
  }

  .settings {
    padding: 0;
    font: inherit;
    font-size: 11px;
    line-height: 14px;
    letter-spacing: 0.08em;
    color: var(--ink-55);
    background: transparent;
    border: 0;
    cursor: pointer;
  }

  .settings:not(:disabled):hover {
    color: var(--ink-80);
  }

  .settings:disabled {
    color: var(--ink-35);
    cursor: default;
  }

  .settings:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: 3px;
  }

  .footer .key {
    color: var(--ink-55);
  }

  .footer .act {
    color: var(--ink-50);
  }
</style>
