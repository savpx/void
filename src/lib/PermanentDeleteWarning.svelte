<script lang="ts">
  import { tick } from "svelte";

  interface Props {
    open: boolean;
    /** Display names of the categories that will be deleted permanently. */
    categories: string[];
    /** True while the acknowledgement is being saved. */
    busy?: boolean;
    error?: string;
    onConfirm: () => void;
    onCancel: () => void;
    onClosed: () => void;
  }

  let {
    open,
    categories,
    busy = false,
    error = "",
    onConfirm,
    onCancel,
    onClosed,
  }: Props = $props();

  let dialog = $state<HTMLDialogElement>();
  let cancelButton = $state<HTMLButtonElement>();
  let errorBox = $state<HTMLParagraphElement>();

  $effect(() => {
    const shouldOpen = open;
    void tick().then(() => {
      if (!dialog) {
        return;
      }
      if (shouldOpen && !dialog.open) {
        dialog.showModal();
        cancelButton?.focus();
      } else if (!shouldOpen && dialog.open) {
        dialog.close();
      }
    });
  });

  // A failed acknowledgement is announced and focused, so a keyboard user
  // lands on the reason the clean did not start.
  $effect(() => {
    if (error) {
      void tick().then(() => errorBox?.focus());
    }
  });

  function handleCancel(event: Event) {
    event.preventDefault();
    // Cancel stays available while the acknowledgement is in flight: the user
    // must be able to back out of a slow save.
    onCancel();
  }
</script>

<dialog
  bind:this={dialog}
  role="alertdialog"
  aria-labelledby="permanent-warning-title"
  aria-describedby="permanent-warning-body permanent-warning-categories"
  oncancel={handleCancel}
  onclose={onClosed}
>
  <h2 id="permanent-warning-title">Delete permanently?</h2>
  <p id="permanent-warning-body">
    These regenerable categories are deleted permanently. Files cannot be restored.
  </p>

  <ul class="items" id="permanent-warning-categories">
    {#each categories as name (name)}
      <li>
        <span class="name">{name}</span>
        <span class="mode">PERMANENT</span>
      </li>
    {/each}
  </ul>

  {#if error}
    <p class="error" role="alert" tabindex="-1" bind:this={errorBox}>
      {error}
    </p>
  {/if}

  <div class="actions">
    <button
      class="secondary"
      type="button"
      bind:this={cancelButton}
      onclick={onCancel}
    >
      CANCEL
    </button>
    <button
      class="confirm"
      type="button"
      disabled={busy}
      aria-busy={busy}
      onclick={onConfirm}
    >
      {busy ? "SAVING…" : "I UNDERSTAND"}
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

  p {
    margin: 12px 0 0;
    font-size: 11px;
    line-height: 18px;
    color: var(--ink-70);
    overflow-wrap: anywhere;
  }

  .error {
    color: var(--accent);
  }

  .error:focus {
    outline: 2px solid var(--accent);
    outline-offset: 2px;
  }

  .items {
    list-style: none;
    margin: 20px 0 0;
    padding: 0;
    border-top: 1px solid var(--line);
  }

  .items li {
    display: flex;
    justify-content: space-between;
    gap: 16px;
    padding: 7px 0;
    border-bottom: 1px solid var(--line);
    font-size: 11px;
    line-height: 14px;
  }

  .name {
    color: var(--fg);
  }

  .mode {
    color: var(--accent);
    letter-spacing: 0.08em;
    white-space: nowrap;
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

  .secondary:disabled,
  .confirm:disabled {
    color: var(--ink-45);
    background: rgba(255, 255, 255, 0.05);
    border-color: var(--line);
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
