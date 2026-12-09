import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/svelte";
import App from "./App.svelte";
import {
  DEFAULT_SETTINGS,
  type CategoryInfo,
  type ScanItem,
  type ScanResult,
} from "./lib/types";

type EventHandler = (event: { payload: unknown }) => void;

const { invoke, listeners } = vi.hoisted(() => ({
  invoke: vi.fn(),
  listeners: new Map<string, (event: { payload: unknown }) => void>(),
}));

vi.mock("@tauri-apps/api/core", () => ({ invoke }));

vi.mock("@tauri-apps/api/event", () => ({
  listen: (event: string, handler: EventHandler) => {
    listeners.set(event, handler);
    return Promise.resolve(() => {
      listeners.delete(event);
    });
  },
}));

const scannedAtMs = 4242;

const categories: CategoryInfo[] = [
  {
    id: "user_temp",
    name: "Temporary files",
    description: "Temporary files of the current user",
    risk: "safe",
    default_selected: true,
  },
  {
    id: "chrome_cache",
    name: "Chrome cache",
    description: "Chrome web cache",
    risk: "safe",
    default_selected: true,
  },
  {
    id: "recycle_bin",
    name: "Recycle Bin",
    description: "Everything in the Recycle Bin",
    risk: "caution",
    default_selected: false,
  },
];

function measuredBin(): ScanItem {
  return {
    category_id: "recycle_bin",
    bytes: 999_000,
    files: 7,
    skipped: 0,
    errors: [],
    pending: false,
  };
}

function scanResult(): ScanResult {
  const items: ScanItem[] = [
    {
      category_id: "user_temp",
      bytes: 1_234_000,
      files: 10,
      skipped: 0,
      errors: [],
      pending: false,
    },
    {
      category_id: "chrome_cache",
      bytes: 987_000,
      files: 5,
      skipped: 0,
      errors: [],
      pending: false,
    },
    { ...measuredBin(), bytes: 0, files: 0, pending: true },
  ];
  return {
    items,
    total_bytes: items.reduce((sum, item) => sum + item.bytes, 0),
    total_files: 15,
    duration_ms: 1234,
    scanned_at_ms: scannedAtMs,
    cancelled: false,
  };
}

/** Let Svelte and the mocked promises settle without relying on real timers. */
async function flush() {
  await act(async () => {
    await Promise.resolve();
    await Promise.resolve();
  });
}

async function until(predicate: () => boolean) {
  for (let turn = 0; turn < 20; turn += 1) {
    if (predicate()) {
      return;
    }
    await flush();
  }
  throw new Error("the UI never reached the expected state");
}

function binCheckbox(): HTMLInputElement | null {
  return screen.queryByRole("checkbox", {
    name: "Recycle Bin",
  }) as HTMLInputElement | null;
}

function binSize(): string {
  const label = binCheckbox()?.closest("label");
  return label?.querySelector(".size")?.textContent?.trim() ?? "";
}

function settingsDialog(): HTMLDialogElement | null {
  return document.querySelector(
    'dialog[aria-labelledby="settings-dialog-title"]',
  );
}

describe("App scan timeout", () => {
  beforeAll(() => {
    // jsdom has no modal dialog implementation.
    Object.defineProperty(HTMLDialogElement.prototype, "showModal", {
      configurable: true,
      value: function (this: HTMLDialogElement) {
        this.setAttribute("open", "");
      },
    });
    Object.defineProperty(HTMLDialogElement.prototype, "close", {
      configurable: true,
      value: function (this: HTMLDialogElement) {
        this.removeAttribute("open");
      },
    });
  });

  beforeEach(() => {
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    invoke.mockImplementation(async (command: string) => {
      switch (command) {
        case "categories":
          return categories;
        case "scan":
          return scanResult();
        case "scan_bin_timeout":
          return undefined;
        default:
          throw new Error(`unexpected command: ${command}`);
      }
    });
  });

  afterEach(() => {
    cleanup();
    vi.useRealTimers();
    invoke.mockReset();
    listeners.clear();
  });

  it("ignores a Recycle Bin result that arrives after the 5 s timeout", async () => {
    render(App);

    await until(() => screen.queryByText("3 LOCATIONS") !== null);

    await fireEvent.click(
      screen.getByRole("button", { name: "Scan for reclaimable space" }),
    );
    await until(() => binCheckbox() !== null);

    expect(binCheckbox()?.closest("label")?.textContent).toContain("measuring…");
    expect(binSize()).toBe("…");

    await act(async () => {
      vi.advanceTimersByTime(5001);
    });
    await flush();

    expect(binCheckbox()?.closest("label")?.textContent).toContain("not measured");
    expect(binSize()).toBe("—");
    expect(invoke).toHaveBeenCalledWith("scan_bin_timeout", {
      scannedAtMs,
    });

    const handler = listeners.get("scan://recycle-bin");
    expect(handler).toBeTypeOf("function");
    await act(async () => {
      handler?.({ payload: { scanned_at_ms: scannedAtMs, item: measuredBin() } });
    });
    await flush();

    expect(binCheckbox()?.closest("label")?.textContent).toContain("not measured");
    expect(binSize()).toBe("—");
  });

  it("starts the results dry-run switch from the saved default", async () => {
    invoke.mockImplementation(async (command: string) => {
      switch (command) {
        case "categories":
          return categories;
        case "get_settings":
          return { ...DEFAULT_SETTINGS, dry_run_default: true };
        case "scan":
          return scanResult();
        case "scan_bin_timeout":
          return undefined;
        default:
          throw new Error(`unexpected command: ${command}`);
      }
    });

    render(App);
    await until(() =>
      invoke.mock.calls.some(([command]) => command === "get_settings"),
    );
    await flush();

    await fireEvent.click(
      screen.getByRole("button", { name: "Scan for reclaimable space" }),
    );
    await until(
      () => screen.queryByRole("checkbox", { name: "DRY RUN" }) !== null,
    );

    const dryRun = screen.getByRole("checkbox", {
      name: "DRY RUN",
    }) as HTMLInputElement;
    expect(dryRun.checked).toBe(true);
  });

  it("opens the settings dialog from the idle footer and the results header", async () => {
    render(App);
    await until(() => screen.queryByText("3 LOCATIONS") !== null);

    await fireEvent.click(screen.getByRole("button", { name: "SETTINGS" }));
    await until(() => settingsDialog()?.open === true);

    await fireEvent.click(screen.getByRole("button", { name: "CLOSE" }));
    await until(() => settingsDialog()?.open !== true);

    await fireEvent.click(
      screen.getByRole("button", { name: "Scan for reclaimable space" }),
    );
    await until(() => binCheckbox() !== null);

    await fireEvent.click(screen.getByRole("button", { name: "SETTINGS" }));
    await until(() => settingsDialog()?.open === true);
  });
});
