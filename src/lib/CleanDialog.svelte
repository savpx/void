<script lang="ts">
  import { tick } from "svelte";
  import { formatBytes, formatCount } from "./format";

  interface DialogItem {
    name: string;
    bytes: number;
    pending?: boolean;
  }

  interface Props {
    open: boolean;
    dryRun: boolean;
    binOnly: boolean;
    categoryCount: number;
    totalBytes: number;
    binItems: number;
    binPending: boolean;
    items: DialogItem[];
    onConfirm: () => void;
    onClose: () => void;
    onClosed: () => void;
  }

  let {
    open,
    dryRun,
    binOnly,
    categoryCount,
    totalBytes,
    binItems,
    binPending,
    items,
    onConfirm,
    onClose,
    onClosed,
  }: Props = $props();

  let dialog = $state<HTMLDialogElement>();
  let cancelButton = $state<HTMLButtonElement>();

  let title = $derived.by(() => {
    if (dryRun) {
      return binOnly
        ? "Preview: permanently empty the Recycle Bin?"
        : `Preview: move ${formatBytes(totalBytes)} to the Recycle Bin?`;
    }
    if (binOnly) {
      return "Permanently empty the Recycle Bin?";
    }
    return `Move ${formatBytes(totalBytes)} to the Recycle Bin?`;
  });

  let body = $derived.by(() => {
    if (dryRun) {
      if (binOnly) {
        return binPending
          ? "Nothing will be deleted. The Recycle Bin size is still being measured."
          : `Nothing will be deleted. This is a preview of the ${formatCount(binItems)} ${
              binItems === 1 ? "item" : "items"
            }, ${formatBytes(totalBytes)} that emptying would destroy.`;
      }
      return "Nothing will be deleted. This only counts what would be moved.";
    }
    if (binOnly) {
      return binPending
        ? "This cannot be undone. The Recycle Bin size is still being measured; Void will query it when cleaning starts."
        : `This cannot be undone. ${formatCount(binItems)} ${
            binItems === 1 ? "item" : "items"
          }, ${formatBytes(totalBytes)} will be destroyed.`;
    }
    return `Files in ${formatCount(categoryCount)} ${
      categoryCount === 1 ? "category" : "categories"
    } will be moved to the Recycle Bin and can be restored until it is emptied. If the Recycle Bin cannot hold a file (disabled bin, quota, unsupported volume), Windows may delete it permanently, and Void will report it as permanently deleted.`;
  });

  let confirmLabel = $derived(
    dryRun ? "RUN PREVIEW" : binOnly ? "EMPTY RECYCLE BIN" : "MOVE TO RECYCLE BIN",
  );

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

  function handleCancel(event: Event) {
    event.preventDefault();
    onClose();
  }
</script>

<dialog
  bind:this={dialog}
  aria-labelledby="clean-dialog-title"
  aria-describedby="clean-dialog-body"
  oncancel={handleCancel}
  onclose={onClosed}
>
  <h2 id="clean-dialog-title">{title}</h2>
  <p id="clean-dialog-body">{body}</p>

  <ul class="items">
    {#each items as item (item.name)}
      <li>
        <span class="name">{item.name}</span>
        <span class="size"
          >{item.pending ? "measuring…" : formatBytes(item.bytes)}</span
        >
      </li>
    {/each}
  </ul>

  <div class="actions">
    <button
      class="secondary"
      type="button"
      bind:this={cancelButton}
      onclick={onClose}
    >
      CANCEL
    </button>
    <button class="confirm" type="button" onclick={onConfirm}>
      {confirmLabel}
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

  .size {
    color: var(--ink-50);
    text-align: right;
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
