<script lang="ts">
  import type { CategoryInfo } from "./types";
  import { formatBytes, formatCount } from "./format";

  interface Props {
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
    onToggle: (id: string) => void;
  }

  let {
    category,
    bytes,
    files,
    skipped,
    errors,
    selected,
    disabled,
    locked,
    dimmed,
    pending,
    notMeasured,
    onToggle,
  }: Props = $props();

  const zero = $derived(!pending && !notMeasured && bytes === 0);
  const countLabel = $derived(
    notMeasured
      ? "not measured"
      : pending
        ? "measuring…"
        : files === null
          ? "… files"
          : `${formatCount(files)} files`,
  );
  const skipLabel = $derived(
    files !== null && !pending && !notMeasured && skipped > 0
      ? ` · ${formatCount(skipped)} skipped`
      : "",
  );
</script>

<label
  class="row"
  class:selected
  class:zero
  class:locked
  class:not-measured={notMeasured}
  class:dimmed
  class:caution={category.risk === "caution"}
  class:is-disabled={disabled}
>
  <span class="rail" aria-hidden="true"></span>

  <input
    class="check"
    type="checkbox"
    aria-label={category.name}
    checked={selected}
    disabled={disabled}
    onchange={() => onToggle(category.id)}
  />

  <span class="text">
    <span class="name">{category.name}</span>
    <span class="description">{countLabel}{skipLabel} · {category.description}</span>
    {#if errors.length > 0}
      <span class="error">could not read: {errors[0]}</span>
    {/if}
  </span>

  <span class="size"
    >{notMeasured ? "—" : pending ? "…" : formatBytes(bytes ?? 0)}</span
  >
  <span class="risk">{category.risk}</span>
</label>

<style>
  .row {
    display: grid;
    grid-template-columns: 2px 16px minmax(0, 1fr) 88px 72px;
    column-gap: 14px;
    align-items: center;
    min-height: 44px;
    padding: 5px 0;
    border-bottom: 1px solid var(--line);
    cursor: pointer;
  }

  .row:last-child {
    border-bottom: 0;
  }

  .row:not(.is-disabled):hover {
    background: rgba(255, 255, 255, 0.03);
  }

  .row:has(.check:focus-visible) {
    background: rgba(255, 255, 255, 0.04);
  }

  .row.is-disabled {
    cursor: default;
  }

  .rail {
    align-self: stretch;
    background: transparent;
  }

  .selected .rail {
    background: var(--accent);
  }

  .check {
    position: relative;
    width: 16px;
    height: 16px;
    margin: 0;
    padding: 0;
    appearance: none;
    border: 1px solid var(--line-strong);
    background: transparent;
    cursor: pointer;
  }

  .check:checked {
    border-color: var(--accent);
    background: var(--accent);
  }

  .check:checked::after {
    content: "";
    position: absolute;
    left: 50%;
    top: 47%;
    width: 3px;
    height: 7px;
    border-right: 2px solid #000000;
    border-bottom: 2px solid #000000;
    transform: translate(-50%, -50%) rotate(45deg);
  }

  .check:disabled {
    cursor: default;
  }

  .check:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: 3px;
  }

  .text {
    display: flex;
    flex-direction: column;
    gap: 2px;
    min-width: 0;
  }

  .name {
    color: var(--fg);
    font-size: 11px;
    line-height: 14px;
  }

  .description {
    color: var(--ink-50);
    font-size: 11px;
    line-height: 14px;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .error {
    color: var(--ink-45);
    font-size: 11px;
    line-height: 14px;
    overflow-wrap: anywhere;
  }

  .size {
    color: var(--ink-80);
    font-size: 11px;
    line-height: 14px;
    text-align: right;
    white-space: nowrap;
  }

  .risk {
    color: var(--ink-50);
    font-size: 11px;
    line-height: 14px;
    letter-spacing: 0.1em;
    text-transform: uppercase;
    text-align: right;
    white-space: nowrap;
  }

  .caution .risk {
    color: var(--ink-70);
  }

  .zero .name {
    color: var(--ink-35);
  }

  .zero .description,
  .zero .error {
    color: var(--ink-25);
  }

  .zero .size,
  .zero .risk {
    color: var(--ink-50);
  }

  .zero .check {
    border-color: var(--line);
  }

  .locked .name {
    color: var(--ink-35);
  }

  .locked .description {
    color: var(--ink-25);
  }

  .locked .size,
  .locked .risk {
    color: var(--ink-35);
  }

  .locked .check {
    border-color: var(--line);
  }

  .not-measured .name {
    color: var(--ink-35);
  }

  .not-measured .description,
  .not-measured .error {
    color: var(--ink-25);
  }

  .not-measured .size,
  .not-measured .risk {
    color: var(--ink-50);
  }

  .not-measured .check {
    border-color: var(--line);
  }

  .dimmed {
    opacity: 0.55;
  }

  @media (forced-colors: active) {
    .check:checked {
      border-color: Highlight;
      background: Highlight;
    }

    .check:checked::after {
      border-color: HighlightText;
    }
  }
</style>
