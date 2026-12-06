<script lang="ts">
  import { version } from "../package.json";
</script>

<main class="app">
  <h1 class="wordmark">Void</h1>
  <p class="version">v{version}</p>

  <span class="action" title="coming soon">
    <button type="button" disabled>Scan</button>
  </span>
</main>

<style>
  .app {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 0.5rem;
  }

  .wordmark {
    margin: 0;
    font-size: 3.5rem;
    font-weight: 600;
    letter-spacing: 0.2em;
    margin-right: -0.2em;
  }

  .version {
    margin: 0;
    font-size: 0.8rem;
    letter-spacing: 0.08em;
    color: #6b6b6b;
  }

  .action {
    margin-top: 2rem;
  }

  .action button {
    padding: 0.6em 2.4em;
    font: inherit;
    color: #5c5c5c;
    background: transparent;
    border: 1px solid #2a2a2a;
    border-radius: 6px;
    /* Disabled placeholders do not receive pointer events in Chromium,
       so the wrapper element shows the tooltip. */
    pointer-events: none;
  }
</style>
