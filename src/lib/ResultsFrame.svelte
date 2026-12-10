<script lang="ts">
  import { tick } from "svelte";
  import type {
    CategoryInfo,
    CleanProgress,
    CleanResult,
    ResultsPhase,
    ScanProgress,
    ScanResult,
  } from "./types";
  import ScanRow from "./ScanRow.svelte";
  import CleanDialog from "./CleanDialog.svelte";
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
    currentCategoryId: string | null;
    binTimedOut: boolean;
    errorText: string;
    locationCount: number;
    dryRun: boolean;
    settingsReady: boolean;
    /** Settings could not be read; cleaning is blocked until they load. */
    settingsBlocked: boolean;
    /** `Settings::permanent_delete_regenerable`; decides the dialog labels. */
    permanentRegenerable: boolean;
    cleanResult: CleanResult | null;
    cleanProgress: CleanProgress | null;
    cleanError: string;
    onToggle: (id: string) => void;
    onCancel: () => void;
    onRescan: () => void;
    onRetry: () => void;
    onToggleDryRun: () => void;
    /** Resolves true once the clean may open its confirmation dialog. */
    onRequestConfirm: () => boolean | Promise<boolean>;
    onConfirmClean: () => void;
    onBackToResults: () => void;
    onOpenSettings: () => void;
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
    currentCategoryId,
    binTimedOut,
    errorText,
    locationCount,
    dryRun,
    settingsReady,
    settingsBlocked,
    permanentRegenerable,
    cleanResult,
    cleanProgress,
    cleanError,
    onToggle,
    onCancel,
    onRescan,
    onRetry,
    onToggleDryRun,
    onRequestConfirm,
    onConfirmClean,
    onBackToResults,
    onOpenSettings,
  }: Props = $props();

  interface Row {
    category: CategoryInfo;
    bytes: number | null;
    files: number | null;
    skipped: number;
    errors: string[];
    selected: boolean;
    disabled: boolean;
    locked: boolean;
    dimmed: boolean;
    pending: boolean;
    notMeasured: boolean;
  }

  /** "1 file" / "2 files", so a single file never reads "1 files". */
  function filesLabel(count: number): string {
    return `${formatCount(count)} ${count === 1 ? "file" : "files"}`;
  }

  let binOnly = $derived(
    selected.length === 1 && selected[0] === "recycle_bin",
  );

  let rows = $derived.by((): Row[] =>
    categories.map((category) => {
      if (phase === "scanning") {
        const event = progress[category.id];
        const notMeasured =
          category.id === "recycle_bin" && binTimedOut && !event;
        return {
          category,
          bytes: event ? event.bytes : null,
          files: event ? event.files : null,
          skipped: 0,
          errors: [],
          selected: false,
          disabled: true,
          locked: false,
          dimmed: false,
          pending: !event && !notMeasured,
          notMeasured,
        };
      }

      const item = result?.items.find(
        (candidate) => candidate.category_id === category.id,
      );
      const binPending = item?.pending === true;
      const notMeasured = binPending && binTimedOut;
      const pending = binPending && !binTimedOut;
      const bytes = pending || notMeasured ? null : (item?.bytes ?? 0);
      const locked =
        phase === "results" &&
        binOnly &&
        category.id !== "recycle_bin";
      return {
        category,
        bytes,
        files: pending || notMeasured ? null : (item?.files ?? 0),
        skipped: pending || notMeasured ? 0 : (item?.skipped ?? 0),
        errors: item?.errors ?? [],
        selected: selected.includes(category.id),
        disabled:
          pending || notMeasured || bytes === 0 || locked || phase === "cleaning",
        locked,
        dimmed: phase === "cleaning",
        pending,
        notMeasured,
      };
    }),
  );

  let selectedDetails = $derived.by(() =>
    categories
      .filter((category) => selected.includes(category.id))
      .map((category) => {
        const item = result?.items.find(
          (candidate) => candidate.category_id === category.id,
        );
        return {
          id: category.id,
          name: category.name,
          bytes: item?.pending ? 0 : (item?.bytes ?? 0),
          files: item?.pending ? 0 : (item?.files ?? 0),
          pending: item?.pending === true,
          permanent:
            category.id !== "recycle_bin" &&
            permanentRegenerable &&
            category.permanent_safe &&
            (item?.files ?? 0) > 0,
        };
      }),
  );

  let binItems = $derived(
    selectedDetails.find((item) => item.id === "recycle_bin")?.files ?? 0,
  );
  let binPendingSelected = $derived(
    selected.includes("recycle_bin") &&
      (result?.items.find((item) => item.category_id === "recycle_bin")
        ?.pending ?? false),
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

  let totalItems = $derived.by(() =>
    result ? result.items.reduce((sum, item) => sum + item.files, 0) : 0,
  );

  let empty = $derived(
    phase === "results" &&
      (result?.total_bytes ?? 0) === 0 &&
      !result?.items.some((item) => item.pending),
  );

  let binFoundNotSelected = $derived.by(() => {
    if (phase !== "results" || selected.includes("recycle_bin")) {
      return 0;
    }
    const item = result?.items.find(
      (candidate) => candidate.category_id === "recycle_bin",
    );
    return item && !item.pending ? item.bytes : 0;
  });
  let binNotSelectedNote = $derived(
    binFoundNotSelected > 0
      ? `${formatBytes(binFoundNotSelected)} in Recycle Bin, not selected`
      : "",
  );

  let summaryBin = $derived(
    cleanResult?.categories.length === 1 &&
      cleanResult.categories[0]?.permanent === true,
  );
  let summaryDry = $derived(cleanResult?.dry_run === true);
  let summaryBinCategory = $derived(
    summaryBin ? cleanResult?.categories[0] : undefined,
  );
  let summaryWouldBytes = $derived(
    cleanResult
      ? cleanResult.categories.reduce((sum, category) => sum + category.bytes, 0)
      : 0,
  );
  let summaryWouldFiles = $derived(
    cleanResult
      ? cleanResult.categories.reduce((sum, category) => sum + category.files, 0)
      : 0,
  );
  let summaryPermanentBytes = $derived(
    cleanResult
      ? cleanResult.categories.reduce(
          (sum, category) => sum + category.bytes_permanent,
          0,
        )
      : 0,
  );
  let summaryPermanentPlanned = $derived(
    cleanResult?.categories.some((category) => category.permanent_by_setting) ===
      true,
  );
  let summaryPermanent = $derived(
    !summaryDry && (cleanResult?.permanent_deleted ?? 0) > 0,
  );
  let summaryWouldPermanentBytes = $derived(
    cleanResult
      ? cleanResult.categories.reduce(
          (sum, category) =>
            sum + (category.permanent_by_setting ? category.bytes : 0),
          0,
        )
      : 0,
  );
  let summaryWouldBinBytes = $derived(
    cleanResult
      ? cleanResult.categories.reduce(
          (sum, category) =>
            sum + (category.permanent_by_setting ? 0 : category.bytes),
          0,
        )
      : 0,
  );
  let summaryPermanentBySetting = $derived(
    cleanResult
      ? cleanResult.categories.reduce(
          (sum, category) =>
            sum +
            (category.permanent_by_setting ? category.permanent_deleted : 0),
          0,
        )
      : 0,
  );
  let summaryPermanentFallback = $derived(
    Math.max(
      0,
      (cleanResult?.permanent_deleted ?? 0) - summaryPermanentBySetting,
    ),
  );
  let summaryBinItems = $derived(
    summaryBin
      ? summaryDry
        ? (summaryBinCategory?.files ?? 0)
        : (cleanResult?.permanent_deleted ?? 0)
      : 0,
  );
  let summaryBinBytes = $derived(
    summaryBin ? (summaryBinCategory?.bytes ?? selectedBytes) : 0,
  );
  let summaryBinFailed = $derived(
    summaryBin &&
      !summaryDry &&
      (cleanResult?.failed ?? 0) > 0 &&
      (cleanResult?.permanent_deleted ?? 0) === 0,
  );
  let summaryLabel = $derived.by(() => {
    if (summaryBin) {
      if (summaryDry) {
        return "WOULD EMPTY";
      }
      return summaryBinFailed
        ? "RECYCLE BIN NOT EMPTIED"
        : "RECYCLE BIN EMPTIED";
    }
    if (summaryDry) {
      if (!summaryPermanentPlanned) {
        return "WOULD MOVE";
      }
      return summaryWouldBinBytes > 0 ? "WOULD CLEAN" : "WOULD DELETE";
    }
    return summaryPermanent ? "FREED" : "MOVED";
  });
  let summaryValue = $derived(
    summaryBin
      ? `${formatCount(summaryBinItems)} ${
          summaryBinItems === 1 ? "item" : "items"
        }`
      : formatBytes(
          summaryDry
            ? summaryWouldBytes
            : summaryPermanent
              ? summaryPermanentBytes
              : (cleanResult?.bytes_moved ?? 0),
        ),
  );
  let summarySubline = $derived.by(() => {
    if (!cleanResult) {
      return "";
    }
    if (summaryBin) {
      const destroyedBytes = summaryBinFailed ? 0 : summaryBinBytes;
      return `${formatBytes(destroyedBytes)} ${
        summaryDry ? "would be destroyed" : "destroyed"
      } · ${formatCount(cleanResult.skipped)} skipped · ${formatCount(cleanResult.failed)} failed`;
    }
    const tail = `${formatCount(cleanResult.skipped)} skipped · ${formatCount(cleanResult.failed)} failed`;
    if (summaryDry) {
      if (summaryPermanentPlanned && summaryWouldBinBytes > 0) {
        return `${formatBytes(summaryWouldPermanentBytes)} would be deleted permanently · ${formatBytes(summaryWouldBinBytes)} would move to the Recycle Bin · ${tail}`;
      }
      if (summaryPermanentPlanned) {
        return `${formatBytes(summaryWouldPermanentBytes)} would be deleted permanently · ${tail}`;
      }
      return `${filesLabel(summaryWouldFiles)} would move · ${tail}`;
    }
    if (summaryPermanent && (cleanResult.bytes_moved ?? 0) > 0) {
      return `${formatBytes(summaryPermanentBytes)} freed now · ${formatBytes(cleanResult.bytes_moved)} can be freed by emptying the Recycle Bin · ${tail}`;
    }
    if (summaryPermanent) {
      return `${formatBytes(summaryPermanentBytes)} freed now · ${tail}`;
    }
    return `${filesLabel(cleanResult.moved)} moved · ${tail}`;
  });
  let summaryPermanentWarning = $derived.by(() => {
    if (!cleanResult || summaryBin) {
      return "";
    }
    const parts: string[] = [];
    if (summaryPermanentBySetting > 0) {
      const count = summaryPermanentBySetting;
      parts.push(
        `${formatCount(count)} ${
          count === 1 ? "file" : "files"
        } in regenerable categories ${count === 1 ? "was" : "were"} permanently deleted and cannot be restored.`,
      );
    }
    if (summaryPermanentFallback > 0) {
      const count = summaryPermanentFallback;
      parts.push(
        `${formatCount(count)} ${
          count === 1 ? "file was" : "files were"
        } permanently deleted because the Recycle Bin could not hold ${
          count === 1 ? "it" : "them"
        }.`,
      );
    }
    return parts.join(" ");
  });
  let summaryMovedNote = $derived(
    !summaryDry && !summaryBin && !summaryPermanent && (cleanResult?.moved ?? 0) > 0
      ? "Empty the Recycle Bin to free the space."
      : "",
  );
  let summaryAbortedNote = $derived(
    cleanResult?.aborted
      ? "The shell stopped part of the clean early; some files in that category were left untouched."
      : "",
  );
  let summaryErrorGroups = $derived.by(() => {
    if (!cleanResult) {
      return [];
    }
    return cleanResult.categories
      .filter((category) => category.errors.length > 0)
      .map((category) => {
        const shown = category.errors.slice(0, 5);
        return {
          id: category.category_id,
          name:
            categories.find(
              (candidate) => candidate.id === category.category_id,
            )?.name ?? category.category_id,
          errors: shown,
          failed: category.failed,
        };
      });
  });
  let summaryNoErrorDetails = $derived(
    cleanResult !== null &&
      cleanResult.failed > 0 &&
      summaryErrorGroups.length === 0,
  );
  let summaryLogPath = $derived(
    cleanResult && !summaryDry ? cleanResult.log_path : "",
  );
  let summaryAnnouncement = $derived.by(() => {
    if (phase !== "summary" || !cleanResult) {
      return undefined;
    }
    return [
      summaryLabel,
      summaryValue,
      summarySubline,
      summaryPermanentWarning,
      summaryMovedNote,
      summaryDry ? "Nothing was deleted" : "",
      summaryAbortedNote,
    ]
      .filter(Boolean)
      .join(". ");
  });

  let heroLabel = $derived.by(() => {
    if (phase === "scanning") {
      return "SCANNING";
    }
    if (phase === "cleaning") {
      if (dryRun && binOnly) {
        return "WOULD EMPTY";
      }
      if (!cleanProgress) {
        return "PREPARING";
      }
      return dryRun ? "PREVIEWING" : "CLEANING";
    }
    if (phase === "summary") {
      return summaryLabel;
    }
    return "SELECTED";
  });

  let heroValue = $derived.by(() => {
    if (phase === "scanning" || phase === "cleaning") {
      return "—";
    }
    if (phase === "summary") {
      return summaryValue;
    }
    return formatBytes(selectedBytes);
  });

  let heroPending = $derived(
    phase === "scanning" || phase === "cleaning",
  );

  let headerState = $derived.by(() => {
    if (phase === "scanning") {
      return "scanning";
    }
    if (phase === "cleaning") {
      if (dryRun) {
        return cleanProgress ? "previewing" : "preparing";
      }
      return "cleaning";
    }
    return "";
  });

  let cleanCategoryName = $derived.by(() => {
    if (!cleanProgress) {
      return "Preparing";
    }
    if (!cleanProgress.category_id) {
      return dryRun ? "Previewing" : "Cleaning";
    }
    return (
      categories.find(
        (category) => category.id === cleanProgress?.category_id,
      )?.name ?? cleanProgress.category_id
    );
  });

  let heroSubline = $derived.by(() => {
    if (phase === "scanning") {
      if (!currentCategory) {
        return "Scanning";
      }
      const event = currentCategoryId ? progress[currentCategoryId] : undefined;
      if (!event) {
        return `Scanning ${currentCategory}`;
      }
      return `Scanning ${currentCategory} · ${formatCount(event.files)} files · ${formatBytes(event.bytes)}`;
    }
    if (phase === "cleaning") {
      if (dryRun && binOnly) {
        return `Recycle Bin · ${formatCount(binItems)} ${
          binItems === 1 ? "item" : "items"
        }, ${formatBytes(selectedBytes)} would be destroyed`;
      }
      if (!cleanProgress) {
        return dryRun ? "Preparing the preview" : "Preparing the clean";
      }
      return `${cleanCategoryName} · ${formatCount(cleanProgress.done_files)}/${formatCount(cleanProgress.total_files)} files ${
        dryRun ? "would be cleaned" : "cleaned"
      }`;
    }
    if (phase === "summary") {
      return summarySubline;
    }
    if (empty && !result?.cancelled) {
      return "Nothing to clean";
    }
    if (!result) {
      return "";
    }
    return `of ${formatBytes(result.total_bytes)} found · ${formatCount(totalItems)} items · ${formatDuration(result.duration_ms)}`;
  });

  let progressPercent = $derived(
    progressTotal > 0
      ? Math.min(100, Math.max(0, (progressCompleted / progressTotal) * 100))
      : 0,
  );

  let progressText = $derived.by(() => {
    const event = currentCategoryId ? progress[currentCategoryId] : undefined;
    const files = event ? `, ${formatCount(event.files)} files` : "";
    return `${Math.min(progressCompleted, progressTotal)} of ${progressTotal} locations scanned${
      currentCategory ? `, now ${currentCategory}` : ""
    }${files}`;
  });

  let cleanPercent = $derived(
    cleanProgress && cleanProgress.total_files > 0
      ? Math.min(
          100,
          Math.max(
            0,
            (cleanProgress.done_files / cleanProgress.total_files) * 100,
          ),
        )
      : 0,
  );

  let cleanProgressText = $derived.by(() => {
    if (dryRun && binOnly) {
      return "Recycle Bin preview";
    }
    if (!cleanProgress) {
      return dryRun ? "Preparing the preview" : "Preparing the clean";
    }
    return `${cleanCategoryName}, ${formatCount(cleanProgress.done_files)} of ${formatCount(cleanProgress.total_files)} files ${
      dryRun ? "would be cleaned" : "cleaned"
    }`;
  });

  let progressWidth = $derived(
    phase === "scanning"
      ? `${progressPercent}%`
      : phase === "cleaning" && cleanProgress
        ? `${cleanPercent}%`
        : undefined,
  );

  let primaryLabel = $derived.by(() => {
    if (binOnly) {
      return dryRun ? "PREVIEW BIN" : "EMPTY RECYCLE BIN";
    }
    return dryRun
      ? `PREVIEW ${formatBytes(selectedBytes)}`
      : `FREE ${formatBytes(selectedBytes)}`;
  });

  let primaryDisabled = $derived(
    selectedBytes <= 0 || phase !== "results" || !settingsReady,
  );

  let dialogOpen = $state(false);
  /** One confirmation request at a time, so a double click cannot leak one. */
  let confirmPending = false;
  let copyState = $state<"idle" | "copied" | "failed">("idle");

  async function copyLogPath() {
    if (!cleanResult?.log_path) {
      return;
    }
    try {
      if (!navigator.clipboard?.writeText) {
        throw new Error("clipboard unavailable");
      }
      await navigator.clipboard.writeText(cleanResult.log_path);
      copyState = "copied";
    } catch {
      copyState = "failed";
    }
  }

  async function openCleanDialog() {
    if (phase !== "results" || primaryDisabled || confirmPending) {
      return;
    }
    confirmPending = true;
    try {
      if ((await onRequestConfirm()) && phase === "results") {
        dialogOpen = true;
      }
    } finally {
      confirmPending = false;
    }
  }

  function closeCleanDialog() {
    dialogOpen = false;
  }

  function confirmCleanDialog() {
    dialogOpen = false;
    onConfirmClean();
  }

  function handleDialogClosed() {
    if (phase === "cleaning") {
      void tick().then(() => cleanStatus?.focus());
      return;
    }
    (primaryButton ?? retryButton)?.focus();
  }

  async function retryClean() {
    if (phase !== "clean-failed" || confirmPending) {
      return;
    }
    confirmPending = true;
    try {
      if (await onRequestConfirm()) {
        dialogOpen = true;
      }
    } finally {
      confirmPending = false;
    }
  }

  $effect(() => {
    if (phase !== "results" && phase !== "clean-failed" && dialogOpen) {
      dialogOpen = false;
    }
  });

  $effect(() => {
    if (phase === "summary") {
      copyState = "idle";
    }
  });

  let cancelButton = $state<HTMLButtonElement>();
  let rescanButton = $state<HTMLButtonElement>();
  let retryButton = $state<HTMLButtonElement>();
  let scanAgainButton = $state<HTMLButtonElement>();
  let backToResultsButton = $state<HTMLButtonElement>();
  let primaryButton = $state<HTMLButtonElement>();
  let cleanStatus = $state<HTMLElement>();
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
      } else if (nextPhase === "failed" || nextPhase === "clean-failed") {
        focusIfIdle(retryButton);
      } else if (nextPhase === "summary") {
        focusIfIdle(
          cleanResult?.dry_run ? backToResultsButton : scanAgainButton,
        );
      }
    });
  });
</script>

<main class="frame">
  <header class="head">
    <div class="head-inner">
      <h1 class="wordmark" aria-label="Void">V<span class="wordmark-dim">O</span>ID</h1>
      <span class="locations">· {locationCount} locations</span>
      <span class="spacer" aria-hidden="true"></span>
      {#if phase === "results"}
        <label class="dry" class:on={dryRun}>
          <span class="dry-text">DRY RUN</span>
          <input
            class="dry-switch"
            type="checkbox"
            checked={dryRun}
            onchange={onToggleDryRun}
          />
        </label>
      {:else if phase === "scanning" || phase === "cleaning"}
        <span class="state">{headerState}</span>
      {/if}
      <button
        class="settings"
        type="button"
        disabled={!settingsReady || phase === "cleaning"}
        onclick={onOpenSettings}
      >
        SETTINGS
      </button>
    </div>
  </header>

  <div class="body">
    {#if phase === "failed" || phase === "clean-failed"}
      <section class="failure" role="alert">
        <h2>{phase === "failed" ? "SCAN FAILED" : "CLEAN FAILED"}</h2>
        <p>{phase === "failed" ? errorText : cleanError}</p>
        <div class="failure-actions">
          <button
            class="secondary"
            type="button"
            bind:this={retryButton}
            onclick={phase === "failed" ? onRetry : retryClean}
          >
            TRY AGAIN
          </button>
          {#if phase === "clean-failed"}
            <button class="secondary" type="button" onclick={onRescan}>
              RESCAN
            </button>
          {/if}
        </div>
      </section>
    {:else}
      <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
      <section
        class="hero"
        class:clean-status={phase === "cleaning"}
        tabindex={phase === "cleaning" ? -1 : undefined}
        bind:this={cleanStatus}
        role={phase === "cleaning" ? "status" : undefined}
        aria-label={phase === "summary"
          ? "Clean result"
          : phase === "cleaning"
            ? "Clean progress"
            : "Scan summary"}
      >
        <p class="hero-label">{heroLabel}</p>
        <output
          class="hero-value"
          class:pending={heroPending}
          aria-live={phase === "cleaning" ? "off" : "polite"}
          aria-atomic="true"
          aria-label={summaryAnnouncement}>{heroValue}</output
        >
        <p class="hero-subline">{heroSubline}</p>
        {#if binNotSelectedNote}
          <p class="hero-note">{binNotSelectedNote}</p>
        {/if}
        {#if phase === "results" && result?.cancelled}
          <p class="hero-note">scan cancelled</p>
        {/if}
        {#if phase === "scanning" || phase === "cleaning"}
          <div
            class="progress"
            class:indeterminate={phase === "cleaning" && !cleanProgress}
            role="progressbar"
            aria-label={phase === "cleaning"
              ? "Clean progress"
              : "Scan progress"}
            aria-valuemin="0"
            aria-valuemax={phase === "scanning" ? progressTotal : 100}
            aria-valuenow={phase === "scanning"
              ? Math.min(progressCompleted, progressTotal)
              : cleanProgress
                ? cleanPercent
                : undefined}
            aria-valuetext={phase === "cleaning"
              ? cleanProgressText
              : progressText}
          >
            <span class="progress-fill" style:width={progressWidth}></span>
          </div>
        {/if}
      </section>

      {#if phase === "summary" && cleanResult}
        <section class="summary" aria-label="Clean result details">
          {#if summaryDry}
            <p class="summary-note">Nothing was deleted</p>
          {/if}
          {#if summaryPermanentWarning}
            <p class="summary-warning">{summaryPermanentWarning}</p>
          {/if}
          {#if summaryErrorGroups.length > 0}
            <div
              class="summary-errors"
              role="region"
              aria-label="Clean errors"
            >
              <p class="errors-label">ERRORS</p>
              {#each summaryErrorGroups as group (group.id)}
                <div class="error-group">
                  <p class="error-category">{group.name}</p>
                  <ul class="error-list">
                    {#each group.errors as error}
                      <li>{error}</li>
                    {/each}
                  </ul>
                  {#if group.failed > group.errors.length}
                    <p class="error-failures">
                      showing {group.errors.length} of {formatCount(group.failed)} failures
                    </p>
                  {/if}
                </div>
              {/each}
            </div>
          {:else if summaryNoErrorDetails}
            <p class="summary-note">No error details were recorded.</p>
          {/if}
          {#if summaryMovedNote}
            <p class="summary-note">{summaryMovedNote}</p>
          {/if}
          {#if summaryAbortedNote}
            <p class="summary-note">{summaryAbortedNote}</p>
          {/if}

          {#if summaryLogPath}
            <div class="log">
              <p class="log-label">LOG</p>
              <div class="log-row">
                <span class="log-path">{summaryLogPath}</span>
                <button
                  class="secondary copy"
                  type="button"
                  onclick={copyLogPath}
                >
                  {copyState === "copied" ? "COPIED" : "COPY PATH"}
                </button>
              </div>
              {#if copyState === "failed"}
                <p class="copy-error">
                  Could not copy. Select the path and copy it manually.
                </p>
              {/if}
            </div>
          {/if}
        </section>
      {:else}
        <div
          class="list"
          role="group"
          aria-label="Cleanup categories"
          aria-busy={phase === "scanning" || phase === "cleaning"}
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
              locked={row.locked}
              dimmed={row.dimmed}
              pending={row.pending}
              notMeasured={row.notMeasured}
              onToggle={onToggle}
            />
          {/each}
        </div>
      {/if}
    {/if}
  </div>

  {#if phase !== "failed" && phase !== "clean-failed"}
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
        {:else if phase === "cleaning"}
          <p class="hint"><span class="act">this cannot be cancelled</span></p>
          <div class="actions">
            <button
              class="primary"
              type="button"
              bind:this={primaryButton}
              disabled
            >
              <span aria-hidden="true">&gt;</span> {primaryLabel}
            </button>
          </div>
        {:else if phase === "summary"}
          <div class="actions">
            {#if cleanResult?.dry_run}
              <button
                class="secondary"
                type="button"
                bind:this={backToResultsButton}
                onclick={onBackToResults}
              >
                BACK TO RESULTS
              </button>
            {/if}
            <button
              class="secondary"
              type="button"
              bind:this={scanAgainButton}
              onclick={onRescan}
            >
              SCAN AGAIN
            </button>
          </div>
        {:else}
          {#if settingsBlocked}
            <p class="hint hint-error">
              Settings could not be read. Try again to retry the read.
            </p>
          {:else}
            <p class="hint"><span class="key">space</span> <span class="act">toggle</span></p>
          {/if}
          <div class="actions">
            <button
              class="secondary"
              type="button"
              bind:this={rescanButton}
              onclick={onRescan}
            >
              RESCAN
            </button>
            <button
              class="primary"
              type="button"
              bind:this={primaryButton}
              disabled={primaryDisabled}
              onclick={openCleanDialog}
            >
              <span aria-hidden="true">&gt;</span> {primaryLabel}
            </button>
          </div>
        {/if}
      </div>
    </footer>
  {/if}

  <CleanDialog
    open={dialogOpen}
    {dryRun}
    {binOnly}
    categoryCount={selected.length}
    totalBytes={selectedBytes}
    {binItems}
    binPending={binPendingSelected}
    items={selectedDetails}
    onConfirm={confirmCleanDialog}
    onClose={closeCleanDialog}
    onClosed={handleDialogClosed}
  />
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
    font-size: 11px;
    line-height: 14px;
    letter-spacing: 0.08em;
    color: var(--accent);
  }

  /* The header always right-aligns SETTINGS, whatever the phase renders. */
  .spacer {
    flex: 1;
  }

  .dry {
    display: flex;
    align-items: center;
    gap: 10px;
    cursor: pointer;
  }

  .dry-text {
    font-size: 11px;
    line-height: 14px;
    letter-spacing: 0.1em;
    color: var(--ink-50);
    text-transform: uppercase;
    white-space: nowrap;
  }

  .dry.on .dry-text {
    color: var(--accent);
  }

  .dry-switch {
    position: relative;
    width: 28px;
    height: 16px;
    margin: 0;
    padding: 0;
    appearance: none;
    border: 1px solid var(--line-strong);
    background: transparent;
    cursor: pointer;
  }

  .dry-switch::after {
    content: "";
    position: absolute;
    top: 2px;
    left: 2px;
    width: 10px;
    height: 10px;
    background: var(--ink-50);
  }

  .dry-switch:checked {
    border-color: var(--accent);
    background: rgba(255, 92, 138, 0.16);
  }

  .dry-switch:checked::after {
    left: 14px;
    background: var(--accent);
  }

  .dry-switch:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: 3px;
  }

  .settings {
    margin-left: 16px;
    padding: 0;
    font: inherit;
    font-size: 11px;
    line-height: 14px;
    letter-spacing: 0.08em;
    color: var(--ink-55);
    background: transparent;
    border: 0;
    text-transform: uppercase;
    white-space: nowrap;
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

  .hero:focus {
    outline: none;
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

  .progress.indeterminate .progress-fill {
    width: 28%;
    animation: clean-slide 1.1s linear infinite;
  }

  @keyframes clean-slide {
    from {
      transform: translateX(-100%);
    }
    to {
      transform: translateX(360%);
    }
  }

  .summary {
    flex: 1;
    min-height: 0;
    overflow-y: auto;
    padding-bottom: 16px;
  }

  .summary-note {
    margin: 8px 0 0;
    font-size: 11px;
    line-height: 18px;
    color: var(--ink-50);
  }

  .summary-warning {
    margin: 12px 0 0;
    padding-left: 12px;
    border-left: 2px solid var(--accent);
    font-size: 11px;
    line-height: 18px;
    color: var(--fg);
    max-width: 720px;
  }

  .summary-errors {
    max-height: 170px;
    margin-top: 16px;
    padding: 10px 0;
    overflow-y: auto;
    border-top: 1px solid var(--line);
    border-bottom: 1px solid var(--line);
    max-width: 720px;
  }

  .summary-errors::-webkit-scrollbar {
    width: 8px;
  }

  .summary-errors::-webkit-scrollbar-track {
    background: transparent;
  }

  .summary-errors::-webkit-scrollbar-thumb {
    background: rgba(255, 255, 255, 0.18);
  }

  .summary-errors::-webkit-scrollbar-button {
    display: none;
    width: 0;
    height: 0;
  }

  .errors-label {
    margin: 0 0 6px;
    font-size: 11px;
    line-height: 14px;
    letter-spacing: 0.14em;
    color: var(--ink-45);
  }

  .error-group + .error-group {
    margin-top: 10px;
  }

  .error-category {
    margin: 0;
    font-size: 11px;
    line-height: 16px;
    color: var(--ink-80);
  }

  .error-list {
    margin: 2px 0 0;
    padding: 0;
    list-style: none;
  }

  .error-list li {
    position: relative;
    padding-left: 12px;
    font-size: 11px;
    line-height: 16px;
    color: var(--ink-50);
    overflow-wrap: anywhere;
  }

  .error-list li::before {
    content: "·";
    position: absolute;
    left: 0;
    color: var(--ink-45);
  }

  .error-failures {
    margin: 2px 0 0;
    padding-left: 12px;
    font-size: 11px;
    line-height: 16px;
    color: var(--ink-45);
  }

  .log {
    margin-top: 24px;
    padding-top: 12px;
    border-top: 1px solid var(--line);
  }

  .log-label {
    margin: 0;
    font-size: 11px;
    line-height: 14px;
    letter-spacing: 0.14em;
    color: var(--ink-45);
  }

  .log-row {
    display: flex;
    align-items: flex-start;
    gap: 12px;
    margin-top: 8px;
  }

  .log-path {
    flex: 1;
    min-width: 0;
    color: var(--ink-80);
    font-size: 11px;
    line-height: 16px;
    overflow-wrap: anywhere;
    user-select: text;
  }

  .copy {
    flex: none;
  }

  .copy-error {
    margin: 8px 0 0;
    font-size: 11px;
    line-height: 16px;
    color: var(--ink-50);
  }

  .summary::-webkit-scrollbar {
    width: 8px;
  }

  .summary::-webkit-scrollbar-track {
    background: transparent;
  }

  .summary::-webkit-scrollbar-thumb {
    background: rgba(255, 255, 255, 0.18);
  }

  .summary::-webkit-scrollbar-button {
    display: none;
    width: 0;
    height: 0;
  }

  @media (prefers-reduced-motion: reduce) {
    .progress.indeterminate .progress-fill {
      animation: none;
      transform: none;
    }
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

  .hint-error {
    color: var(--accent);
    white-space: normal;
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

  .primary {
    width: 196px;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    gap: 8px;
    padding: 0 12px;
    border: 1px solid transparent;
  }

  .primary:disabled {
    color: var(--ink-35);
    background: rgba(255, 255, 255, 0.05);
    border-color: var(--line);
    cursor: default;
    pointer-events: none;
  }

  .primary:not(:disabled) {
    color: #000000;
    background: var(--accent);
    border-color: var(--accent);
    cursor: pointer;
  }

  .primary:not(:disabled):hover {
    background: #ff7ba1;
    border-color: #ff7ba1;
  }

  .primary:not(:disabled):active {
    background: #ff4a7d;
    border-color: #ff4a7d;
  }

  .primary:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: 3px;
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

  .failure-actions {
    display: flex;
    align-items: center;
    gap: 8px;
    margin-top: 20px;
  }

  @media (max-width: 899px) {
    .frame {
      --frame-inset: 16px;
    }
  }
</style>
