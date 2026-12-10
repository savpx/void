<script lang="ts">
  import { tick } from "svelte";
  import {
    DEFAULT_SETTINGS,
    type AutostartStatus,
    type Settings,
  } from "./types";

  interface Props {
    open: boolean;
    settings: Settings;
    /** `null` until `autostart_status` resolves. */
    autostart: AutostartStatus | null;
    /** True when the `autostart_status` call itself failed. */
    autostartReadFailed: boolean;
    ready: boolean;
    /** The settings file could not be read; saving would reset it. */
    blocked?: boolean;
    error?: string;
    autostartError?: string;
    onSave: (settings: Settings) => void | Promise<void>;
    onAutostart: (enabled: boolean) => void | Promise<unknown>;
    onClose: () => void;
    onClosed: () => void;
  }

  let {
    open,
    settings,
    autostart = null,
    autostartReadFailed = false,
    ready,
    blocked = false,
    error = "",
    autostartError = "",
    onSave,
    onAutostart,
    onClose,
    onClosed,
  }: Props = $props();

  let dialog = $state<HTMLDialogElement>();
  let firstField = $state<HTMLInputElement>();
  let dryRun = $state(false);
  let permanentDelete = $state(true);
  let retention = $state<number | undefined>(
    DEFAULT_SETTINGS.log_retention_days,
  );
  let startup = $state(false);
  let startupBusy = $state(false);
  let noticeVisible = $state(false);
  let saving = $state(false);
  let wasOpen = false;
  /** One notice per session: the flag on disk is only cleared by a save. */
  let noticeShown = false;

  const MIN_RETENTION_DAYS = 1;
  const MAX_RETENTION_DAYS = 365;
  const AUTOSTART_NOTE_ID = "settings-autostart-note";

  /**
   * One state at a time: while the registry write is in flight nothing claims
   * On or Off, so the text and the switch cannot contradict each other.
   */
  const autostartState = $derived.by(() => {
    if (startupBusy) {
      return "Saving...";
    }
    if (autostartReadFailed) {
      return "Unknown";
    }
    if (autostart === null) {
      return "Checking...";
    }
    if (!autostart.available) {
      return "Not available";
    }
    if (autostart.enabled === null) {
      return "Unknown";
    }
    return autostart.enabled ? "On" : "Off";
  });

  const autostartNote = $derived.by(() => {
    if (autostartReadFailed) {
      return "Could not read the startup setting.";
    }
    if (autostart === null) {
      return "";
    }
    if (!autostart.available) {
      return "Available in the installed build only.";
    }
    if (autostart.enabled === null) {
      return "Could not read the startup setting.";
    }
    return "";
  });

  /** A disabled input loses focus, so the switch stays focusable and guarded. */
  const autostartBlocked = $derived(
    startupBusy || autostartReadFailed || autostart === null || !autostart.available,
  );

  /** One alert area, so a settings error and a registry error never stack. */
  const dialogError = $derived(error || autostartError);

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
    // Nothing is seeded or shown before the real values arrive.
    const shouldOpen = open && ready;
    if (shouldOpen && !wasOpen) {
      dryRun = settings.dry_run_default;
      permanentDelete = settings.permanent_delete_regenerable;
      retention = settings.log_retention_days;
      // Opening the dialog never writes. The notice is shown once per
      // session, and the flag stays on disk until SAVE clears it.
      noticeVisible = settings.corrupt_recovered && !noticeShown;
      noticeShown = noticeShown || noticeVisible;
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

  $effect(() => {
    // The registry is the source of truth: follow the live value, but let a
    // toggle that is still being written keep its optimistic position.
    if (!startupBusy) {
      startup = autostart?.enabled === true;
    }
  });

  async function toggleAutostart(event: Event) {
    const input = event.currentTarget as HTMLInputElement;
    if (autostartBlocked) {
      // The switch stays focusable, so a guarded click has to put the DOM
      // back in line with the state the dialog is showing.
      input.checked = startup;
      return;
    }
    const enabled = input.checked;
    startup = enabled;
    startupBusy = true;
    try {
      await onAutostart(enabled);
    } catch {
      // The parent shows the error and the switch returns to the live value.
      startup = autostart?.enabled === true;
    } finally {
      startupBusy = false;
    }
  }

  function handleCancel(event: Event) {
    // Escape must not close the dialog while a write is in flight, so a late
    // error stays visible.
    event.preventDefault();
    if (saving || startupBusy) {
      return;
    }
    onClose();
  }

  function clampOnBlur() {
    retention = clampRetention(retention);
  }

  async function save() {
    // A registry write must finish first: closing on SAVE would hide a late
    // autostart error. A settings file that could not be read is never
    // replaced with defaults, so saving stays off until it loads.
    if (saving || startupBusy || !ready || blocked) {
      return;
    }
    saving = true;
    const days = clampRetention(retention);
    retention = days;
    try {
      await onSave({
        ...settings,
        dry_run_default: dryRun,
        permanent_delete_regenerable: permanentDelete,
        log_retention_days: days,
        corrupt_recovered: false,
      });
      // A manual save also clears the one-time notice.
      noticeVisible = false;
    } catch {
      // The parent shows the write error and keeps the dialog open.
    } finally {
      saving = false;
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
      settings.json was invalid and has been reset to defaults.
    </p>
  {/if}

  {#if dialogError}
    <p class="error" role="alert">{dialogError}</p>
  {/if}

  {#if blocked}
    <p class="error" role="alert">
      The settings file could not be read. Saving is unavailable until it
      loads.
    </p>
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

    <div class="row">
      <label class="label" for="settings-permanent-delete"
        >PERMANENT DELETE</label
      >
      <input
        id="settings-permanent-delete"
        class="switch"
        type="checkbox"
        bind:checked={permanentDelete}
        aria-describedby="settings-permanent-note"
      />
    </div>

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

    <div class="row">
      <label class="label" for="settings-autostart">START WITH WINDOWS</label>
      <span class="startup-state" aria-live="polite">{autostartState}</span>
      <input
        id="settings-autostart"
        class="switch"
        type="checkbox"
        checked={startup}
        aria-disabled={autostartBlocked}
        aria-describedby={autostartNote ? AUTOSTART_NOTE_ID : undefined}
        onchange={toggleAutostart}
      />
    </div>
  </div>

  {#if autostartNote}
    <p class="note" id={AUTOSTART_NOTE_ID}>{autostartNote}</p>
  {/if}

  <p class="note" id="settings-permanent-note">
    Regenerable caches, error reports and crash dumps are deleted permanently
    instead of going to the Recycle Bin. They cannot be restored. Temporary
    files and the Recycle Bin keep their current behaviour.
  </p>

  <p class="note">Russian arrives in v1.2.</p>

  <div class="actions">
    <button
      class="secondary"
      type="button"
      disabled={saving || startupBusy}
      onclick={onClose}>CLOSE</button
    >
    <button
      class="confirm"
      type="button"
      disabled={saving || startupBusy || !ready || blocked}
      aria-busy={saving}
      onclick={save}
    >
      SAVE
    </button>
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
    padding-left: 8px;
    border-left: 2px solid var(--accent);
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

  .startup-state {
    margin-left: auto;
    color: var(--ink-70);
    text-align: right;
  }

  .label[for] {
    cursor: pointer;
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

  .switch[aria-disabled="true"] {
    cursor: default;
    opacity: 0.55;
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

  .secondary:not(:disabled):hover {
    background: rgba(255, 255, 255, 0.06);
  }

  .secondary:not(:disabled):active {
    background: rgba(255, 255, 255, 0.09);
  }

  .secondary:disabled {
    color: var(--ink-35);
    background: transparent;
    cursor: default;
  }

  .confirm {
    color: #000000;
    background: var(--accent);
    border: 1px solid var(--accent);
  }

  .confirm:not(:disabled):hover {
    background: #ff7ba1;
    border-color: #ff7ba1;
  }

  .confirm:not(:disabled):active {
    background: #ff4a7d;
    border-color: #ff4a7d;
  }

  .confirm:disabled {
    color: var(--ink-45);
    background: rgba(255, 255, 255, 0.05);
    border-color: var(--line);
    cursor: default;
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
