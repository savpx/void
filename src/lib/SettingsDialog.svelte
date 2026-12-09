<script lang="ts">
  import { tick } from "svelte";
  import { DEFAULT_SETTINGS, type Settings } from "./types";

  interface Props {
    open: boolean;
    settings: Settings;
    error?: string;
    onSave: (settings: Settings) => void | Promise<void>;
    onRecover: (settings: Settings) => void | Promise<void>;
    onClose: () => void;
    onClosed: () => void;
  }

  let {
    open,
    settings,
    error = "",
    onSave,
    onRecover,
    onClose,
    onClosed,
  }: Props = $props();

  let dialog = $state<HTMLDialogElement>();
  let firstField = $state<HTMLInputElement>();
  let dryRun = $state(false);
  let retention = $state<number | undefined>(
    DEFAULT_SETTINGS.log_retention_days,
  );
  let noticeVisible = $state(false);
  let wasOpen = false;
  let recoveryAttempted = false;

  const MIN_RETENTION_DAYS = 1;
  const MAX_RETENTION_DAYS = 365;

  function clampRetention(value: number | undefined): number {
    if (value === undefined || !Number.isFinite(value)) {
      return DEFAULT_SETTINGS.log_retention_days;
    }
    return Math.min(
      MAX_RETENTION_DAYS,
      Math.max(MIN_RETENTION_DAYS, Math.round(value)),
    );
  }

  $effect(() => {
    const shouldOpen = open;
    if (shouldOpen && !wasOpen) {
      dryRun = settings.dry_run_default;
      retention = settings.log_retention_days;
      noticeVisible = settings.corrupt_recovered;
      recoveryAttempted = false;
    }

    // Persist the cleared flag as soon as the notice is displayed, so closing
    // with Escape cannot repeat it on the next open. The notice itself stays
    // visible for this session.
    if (shouldOpen && settings.corrupt_recovered && !recoveryAttempted) {
      recoveryAttempted = true;
      noticeVisible = true;
      const cleared = { ...settings, corrupt_recovered: false };
      void Promise.resolve(onRecover(cleared)).catch(() => {
        // The parent reports a failed save; the notice stays for this session.
      });
    }

    wasOpen = shouldOpen;
    void tick().then(() => {
      if (!dialog) {
        return;
      }
      if (shouldOpen && !dialog.open) {
        dialog.showModal();
        firstField?.focus();
      } else if (!shouldOpen && dialog.open) {
        dialog.close();
      }
    });
  });

  function handleCancel(event: Event) {
    event.preventDefault();
    onClose();
  }

  function clampOnBlur() {
    retention = clampRetention(retention);
  }

  async function save() {
    const days = clampRetention(retention);
    retention = days;
    try {
      await onSave({
        ...settings,
        dry_run_default: dryRun,
        log_retention_days: days,
        corrupt_recovered: false,
      });
      // A manual save also clears the one-time notice.
      noticeVisible = false;
    } catch {
      // The parent shows the error and keeps the dialog open.
    }
  }
</script>

<dialog
  bind:this={dialog}
  aria-labelledby="settings-dialog-title"
  oncancel={handleCancel}
  onclose={onClosed}
>
  <h2 id="settings-dialog-title">Settings</h2>

  {#if noticeVisible}
    <p class="notice" role="status">
      settings.json was corrupt and has been reset to defaults. The previous
      file could not be read.
    </p>
  {/if}

  {#if error}
    <p class="error" role="alert">{error}</p>
  {/if}

  <div class="rows">
    <label class="row">
      <span class="label">DRY RUN BY DEFAULT</span>
      <input
        class="switch"
        type="checkbox"
        bind:checked={dryRun}
        bind:this={firstField}
      />
    </label>

    <label class="row" for="settings-retention-days">
      <span class="label">KEEP LOGS (DAYS)</span>
      <input
        id="settings-retention-days"
        class="number"
        type="number"
        min={MIN_RETENTION_DAYS}
        max={MAX_RETENTION_DAYS}
        step="1"
        bind:value={retention}
        onblur={clampOnBlur}
      />
    </label>

    <div class="row">
      <span class="label">LANGUAGE</span>
      <span class="value">English</span>
    </div>
  </div>

  <p class="note">Russian arrives in v1.2.</p>

  <div class="actions">
    <button class="secondary" type="button" onclick={onClose}>CLOSE</button>
    <button class="confirm" type="button" onclick={save}>SAVE</button>
  </div>
</dialog>

<style>
  dialog {
    width: 420px;
    max-width: calc(100vw - 32px);
    max-height: calc(100vh - 32px);
    margin: auto;
    padding: 24px;
    overflow: auto;
    color: var(--fg);
    background: var(--bg);
    border: 1px solid var(--line-strong);
    border-radius: 0;
    box-shadow: none;
  }

  dialog::backdrop {
    background: rgba(0, 0, 0, 0.72);
  }

  h2 {
    margin: 0;
    font-size: 22px;
    line-height: 1.2;
    font-weight: 400;
    letter-spacing: -0.01em;
    color: var(--fg);
  }

  .notice,
  .error,
  .note {
    margin: 12px 0 0;
    font-size: 11px;
    line-height: 18px;
    color: var(--ink-70);
    overflow-wrap: anywhere;
  }

  .notice {
    color: var(--accent);
  }

  .error {
    color: var(--accent);
  }

  .rows {
    margin: 20px 0 0;
    border-top: 1px solid var(--line);
  }

  .row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 16px;
    min-height: 44px;
    padding: 7px 0;
    border-bottom: 1px solid var(--line);
    font-size: 11px;
    line-height: 14px;
  }

  .label {
    letter-spacing: 0.1em;
    color: var(--ink-70);
    text-transform: uppercase;
  }

  .value {
    color: var(--fg);
  }

  .switch {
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

  .switch::after {
    content: "";
    position: absolute;
    top: 2px;
    left: 2px;
    width: 10px;
    height: 10px;
    background: var(--ink-50);
  }

  .switch:checked {
    border-color: var(--accent);
    background: rgba(255, 92, 138, 0.16);
  }

  .switch:checked::after {
    left: 14px;
    background: var(--accent);
  }

  .switch:focus-visible,
  .number:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: 3px;
  }

  .number {
    width: 72px;
    height: 30px;
    padding: 0 8px;
    font: inherit;
    font-size: 11px;
    color: var(--fg);
    background: var(--surface);
    border: 1px solid var(--line-control);
    border-radius: 0;
  }

  .note {
    color: var(--ink-50);
  }

  .actions {
    display: flex;
    justify-content: flex-end;
    align-items: center;
    gap: 8px;
    margin-top: 24px;
  }

  .secondary,
  .confirm {
    height: 30px;
    padding: 0 12px;
    font: inherit;
    font-size: 11px;
    line-height: 1;
    letter-spacing: 0.08em;
    text-transform: uppercase;
    border-radius: 0;
    cursor: pointer;
  }

  .secondary {
    color: var(--ink-80);
    background: transparent;
    border: 1px solid var(--line-control);
  }

  .secondary:hover {
    background: rgba(255, 255, 255, 0.06);
  }

  .secondary:active {
    background: rgba(255, 255, 255, 0.09);
  }

  .confirm {
    color: #000000;
    background: var(--accent);
    border: 1px solid var(--accent);
  }

  .confirm:hover {
    background: #ff7ba1;
    border-color: #ff7ba1;
  }

  .confirm:active {
    background: #ff4a7d;
    border-color: #ff4a7d;
  }

  .secondary:focus-visible,
  .confirm:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: 3px;
  }

  @media (max-width: 480px) {
    dialog {
      padding: 20px;
    }
  }
</style>
