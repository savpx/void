<script lang="ts">
  import { onMount } from "svelte";
  import { version } from "../package.json";

  let button: HTMLButtonElement;
  let activated = $state(false);

  function scan() {
    activated = true;
  }

  function onKeyDown(event: KeyboardEvent) {
    document.documentElement.classList.add("kb");

    if (event.key === "Enter" && document.activeElement === document.body) {
      event.preventDefault();
      button.focus();
      scan();
    }
  }

  function onPointerDown() {
    document.documentElement.classList.remove("kb");
  }

  onMount(() => {
    button.focus();
    window.addEventListener("keydown", onKeyDown, true);
    window.addEventListener("pointerdown", onPointerDown, true);

    return () => {
      window.removeEventListener("keydown", onKeyDown, true);
      window.removeEventListener("pointerdown", onPointerDown, true);
      document.documentElement.classList.remove("kb");
    };
  });
</script>

<main class="stage">
  <div class="idle">
    <h1 class="wordmark" aria-label="Void">V<span class="wordmark-dim">O</span>ID</h1>
    <div class="bar" aria-hidden="true"></div>

    <p class="status" aria-live="polite" aria-atomic="true">
      <span class="version">v{version}</span><span class="sep">{" · "}</span>{#if activated}<span class="message">SCANNER NOT WIRED YET</span>{:else}<span class="locations">10 LOCATIONS</span><span class="sep">{" · "}</span><span class="preview">PREVIEW</span>{/if}
    </p>

    <button
      class="scan"
      type="button"
      aria-label="Scan for reclaimable space"
      bind:this={button}
      onclick={scan}
    >
      <span class="prompt" aria-hidden="true">&gt;</span>
      <span class="action">scan</span>
      <span class="hint">click or enter</span>
    </button>
  </div>

  <p class="footer"><span class="key">ENTER</span> <span class="act">SCAN</span></p>
</main>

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

  .message {
    color: var(--ink-55);
  }

  .sep,
  .preview {
    color: var(--ink-50);
  }

  .locations {
    color: var(--accent);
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
