import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/svelte";
import App from "./App.svelte";
import {
  DEFAULT_AUTOSTART,
  DEFAULT_SETTINGS,
  type AutostartStatus,
  type CategoryInfo,
  type CleanRequest,
  type CleanResult,
  type ScanItem,
  type ScanResult,
  type Settings,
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

function cleanResult(): CleanResult {
  return {
    dry_run: false,
    moved: 15,
    failed: 0,
    permanent_deleted: 0,
    skipped: 0,
    bytes_moved: 2_221_000,
    log_path: "",
    categories: [],
    aborted: false,
  };
}

/** Let Svelte and the mocked promises settle without relying on real timers. */
async function flush() {
  await act(async () => {
    await Promise.resolve();
    await Promise.resolve();
  });
}

/** A promise the test settles itself, so the pending state can be observed. */
function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (reason?: unknown) => void;
  const promise = new Promise<T>((done, fail) => {
    resolve = done;
    reject = fail;
  });
  return { promise, resolve, reject };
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

function startupSwitch(): HTMLInputElement {
  return screen.getByRole("checkbox", {
    name: /start with windows/i,
  }) as HTMLInputElement;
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
        case "autostart_status":
          return { ...DEFAULT_AUTOSTART };
        case "get_settings":
          return { ...DEFAULT_SETTINGS };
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
        case "autostart_status":
          return { ...DEFAULT_AUTOSTART };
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

  it("does not write settings when the dialog opens, and SAVE clears the corrupt flag", async () => {
    invoke.mockImplementation((command: string) => {
      switch (command) {
        case "categories":
          return Promise.resolve(categories);
        case "autostart_status":
          return Promise.resolve({ ...DEFAULT_AUTOSTART });
        case "get_settings":
          return Promise.resolve({ ...DEFAULT_SETTINGS, corrupt_recovered: true });
        case "save_settings":
          return Promise.resolve(undefined);
        case "scan_bin_timeout":
          return Promise.resolve(undefined);
        default:
          throw new Error(`unexpected command: ${command}`);
      }
    });

    render(App);
    await until(() =>
      invoke.mock.calls.some(([command]) => command === "get_settings"),
    );
    await flush();

    const saveCalls = () =>
      invoke.mock.calls.filter(([command]) => command === "save_settings")
        .length;

    await fireEvent.click(screen.getByRole("button", { name: "SETTINGS" }));
    await until(() => settingsDialog()?.open === true);
    expect(screen.getByText(/was invalid/i)).toBeTruthy();
    await flush();
    expect(saveCalls()).toBe(0);

    await fireEvent.click(screen.getByRole("button", { name: "CLOSE" }));
    await until(() => settingsDialog()?.open !== true);
    await fireEvent.click(screen.getByRole("button", { name: "SETTINGS" }));
    await until(() => settingsDialog()?.open === true);
    expect(screen.queryByText(/was invalid/i)).toBeNull();
    await flush();
    expect(saveCalls()).toBe(0);

    await fireEvent.click(screen.getByRole("button", { name: "SAVE" }));
    await until(() => saveCalls() === 1);
    expect(invoke).toHaveBeenLastCalledWith("save_settings", {
      settings: { ...DEFAULT_SETTINGS, corrupt_recovered: false },
    });
  });

  it("keeps SETTINGS disabled until the settings have loaded", async () => {
    let finishLoad: (settings: Settings) => void = () => {};

    invoke.mockImplementation((command: string) => {
      switch (command) {
        case "categories":
          return Promise.resolve(categories);
        case "autostart_status":
          return Promise.resolve({ ...DEFAULT_AUTOSTART });
        case "get_settings":
          return new Promise<Settings>((resolve) => {
            finishLoad = resolve;
          });
        case "scan_bin_timeout":
          return Promise.resolve(undefined);
        default:
          throw new Error(`unexpected command: ${command}`);
      }
    });

    render(App);
    await until(() => screen.queryByText("3 LOCATIONS") !== null);

    const idleSettings = () =>
      screen.getByRole("button", { name: "SETTINGS" }) as HTMLButtonElement;
    expect(idleSettings().disabled).toBe(true);
    expect(settingsDialog()?.open).not.toBe(true);

    finishLoad({ ...DEFAULT_SETTINGS });
    await until(() => idleSettings().disabled === false);

    await fireEvent.click(idleSettings());
    await until(() => settingsDialog()?.open === true);
  });

  it("seeds a saved dry-run default from the results screen before a clean starts", async () => {
    invoke.mockImplementation((command: string) => {
      switch (command) {
        case "categories":
          return Promise.resolve(categories);
        case "autostart_status":
          return Promise.resolve({ ...DEFAULT_AUTOSTART });
        case "get_settings":
          return Promise.resolve({ ...DEFAULT_SETTINGS });
        case "save_settings":
          return Promise.resolve(undefined);
        case "scan":
          return Promise.resolve(scanResult());
        case "scan_bin_timeout":
          return Promise.resolve(undefined);
        case "clean":
          return new Promise<CleanResult>(() => {});
        default:
          throw new Error(`unexpected command: ${command}`);
      }
    });

    render(App);
    await until(() => screen.queryByText("3 LOCATIONS") !== null);
    await fireEvent.click(
      screen.getByRole("button", { name: "Scan for reclaimable space" }),
    );
    await until(() => binCheckbox() !== null);

    // Save DRY RUN BY DEFAULT without touching the results switch.
    await fireEvent.click(screen.getByRole("button", { name: "SETTINGS" }));
    await until(() => settingsDialog()?.open === true);
    await fireEvent.click(
      screen.getByRole("checkbox", { name: /dry run by default/i }),
    );
    await fireEvent.click(screen.getByRole("button", { name: "SAVE" }));
    await until(() => settingsDialog()?.open !== true);

    const dryLabel = () =>
      screen
        .getByRole("checkbox", { name: "DRY RUN" })
        .closest("label") as HTMLLabelElement;
    await until(() => dryLabel().classList.contains("on"));

    await fireEvent.click(screen.getByRole("button", { name: /^preview/i }));
    await until(
      () =>
        screen.queryByRole("button", { name: /run preview/i }) !== null,
    );
    await fireEvent.click(
      screen.getByRole("button", { name: /run preview/i }),
    );
    await until(() =>
      invoke.mock.calls.some(([command]) => command === "clean"),
    );

    const call = invoke.mock.calls.find(([command]) => command === "clean");
    const request = (call?.[1] as { request: CleanRequest }).request;
    expect(request.dry_run).toBe(true);
    expect(request.confirmed).toBe(false);
  });

  it("does not let a delayed settings read relabel a clean that already started", async () => {
    let finishLoad: (settings: Settings) => void = () => {};

    invoke.mockImplementation((command: string) => {
      switch (command) {
        case "categories":
          return Promise.resolve(categories);
        case "autostart_status":
          return Promise.resolve({ ...DEFAULT_AUTOSTART });
        case "get_settings":
          return new Promise<Settings>((resolve) => {
            finishLoad = resolve;
          });
        case "scan":
          return Promise.resolve(scanResult());
        case "scan_bin_timeout":
          return Promise.resolve(undefined);
        case "clean":
          return new Promise<CleanResult>(() => {});
        default:
          throw new Error(`unexpected command: ${command}`);
      }
    });

    render(App);
    await until(() => screen.queryByText("3 LOCATIONS") !== null);
    await fireEvent.click(
      screen.getByRole("button", { name: "Scan for reclaimable space" }),
    );
    await until(() => binCheckbox() !== null);

    await fireEvent.click(screen.getByRole("button", { name: /^free/i }));
    await until(
      () =>
        screen.queryByRole("button", {
          name: /move to recycle bin/i,
        }) !== null,
    );
    await fireEvent.click(
      screen.getByRole("button", { name: /move to recycle bin/i }),
    );
    const state = () =>
      document.querySelector(".head .state")?.textContent?.trim() ?? "";
    await until(() => state() === "cleaning");

    // The read arrives late, after the real clean started.
    finishLoad({ ...DEFAULT_SETTINGS, dry_run_default: true });
    await flush();
    await flush();

    expect(state()).toBe("cleaning");
    expect(screen.queryByText("PREVIEWING")).toBeNull();
  });

  it("does not relabel a running clean when a settings save lands", async () => {
    let finishSave = () => {};
    let finishClean: (result: CleanResult) => void = () => {};

    invoke.mockImplementation((command: string) => {
      switch (command) {
        case "categories":
          return Promise.resolve(categories);
        case "autostart_status":
          return Promise.resolve({ ...DEFAULT_AUTOSTART });
        case "get_settings":
          return Promise.resolve({ ...DEFAULT_SETTINGS });
        case "save_settings":
          return new Promise<void>((resolve) => {
            finishSave = resolve;
          });
        case "scan":
          return Promise.resolve(scanResult());
        case "scan_bin_timeout":
          return Promise.resolve(undefined);
        case "clean":
          return new Promise<CleanResult>((resolve) => {
            finishClean = resolve;
          });
        default:
          throw new Error(`unexpected command: ${command}`);
      }
    });

    render(App);
    await until(() => screen.queryByText("3 LOCATIONS") !== null);
    await fireEvent.click(
      screen.getByRole("button", { name: "Scan for reclaimable space" }),
    );
    await until(() => binCheckbox() !== null);

    // Start a settings save, then start a real clean before it completes.
    await fireEvent.click(screen.getByRole("button", { name: "SETTINGS" }));
    await until(() => settingsDialog()?.open === true);
    await fireEvent.click(
      screen.getByRole("checkbox", { name: /dry run by default/i }),
    );
    await fireEvent.click(screen.getByRole("button", { name: "SAVE" }));
    await until(() =>
      invoke.mock.calls.some(([command]) => command === "save_settings"),
    );

    await fireEvent.click(screen.getByRole("button", { name: /^free/i }));
    await until(
      () =>
        screen.queryByRole("button", {
          name: /move to recycle bin/i,
        }) !== null,
    );
    await fireEvent.click(
      screen.getByRole("button", { name: /move to recycle bin/i }),
    );
    const state = () =>
      document.querySelector(".head .state")?.textContent?.trim() ?? "";
    await until(() => state() === "cleaning");

    finishSave();
    await flush();

    expect(state()).toBe("cleaning");
    expect(screen.queryByText("PREVIEWING")).toBeNull();
    finishClean(cleanResult());
  });

  it("keeps the autostart toggle disabled in the portable build", async () => {
    render(App);
    await until(() => screen.queryByText("3 LOCATIONS") !== null);

    await fireEvent.click(screen.getByRole("button", { name: "SETTINGS" }));
    await until(() => settingsDialog()?.open === true);

    const startup = startupSwitch();
    expect(startup.disabled).toBe(false);
    expect(startup.getAttribute("aria-disabled")).toBe("true");
    await until(
      () => screen.queryByText("Available in the installed build only.") !== null,
    );

    await fireEvent.click(startup);
    await flush();

    expect(
      invoke.mock.calls.some(([command]) => command === "set_autostart"),
    ).toBe(false);
    expect(startup.checked).toBe(false);
  });

  it("shows only one pending state while the autostart write is in flight", async () => {
    const write = deferred<AutostartStatus>();
    invoke.mockImplementation((command: string) => {
      switch (command) {
        case "categories":
          return Promise.resolve(categories);
        case "autostart_status":
          return Promise.resolve({ available: true, enabled: false });
        case "get_settings":
          return Promise.resolve({ ...DEFAULT_SETTINGS });
        case "set_autostart":
          return write.promise;
        case "scan_bin_timeout":
          return Promise.resolve(undefined);
        default:
          throw new Error(`unexpected command: ${command}`);
      }
    });

    render(App);
    await until(() => screen.queryByText("3 LOCATIONS") !== null);
    await fireEvent.click(screen.getByRole("button", { name: "SETTINGS" }));
    await until(() => settingsDialog()?.open === true);

    const startup = startupSwitch();
    await until(() => startup.getAttribute("aria-disabled") === "false");
    expect(startup.checked).toBe(false);
    expect(screen.getByText("Off")).toBeTruthy();

    await fireEvent.click(startup);

    await until(() =>
      invoke.mock.calls.some(([command]) => command === "set_autostart"),
    );
    expect(invoke).toHaveBeenCalledWith("set_autostart", { enabled: true });
    // The switch holds the optimistic value, and the text says neither On nor
    // Off until the registry answers.
    expect(startup.checked).toBe(true);
    expect(startup.getAttribute("aria-disabled")).toBe("true");
    expect(screen.getByText("Saving...")).toBeTruthy();
    expect(screen.queryByText("On")).toBeNull();
    expect(screen.queryByText("Off")).toBeNull();

    write.resolve({ available: true, enabled: true });
    await until(() => screen.queryByText("Saving...") === null);

    expect(startup.checked).toBe(true);
    expect(screen.getByText("On")).toBeTruthy();
    expect(startup.getAttribute("aria-disabled")).toBe("false");
  });

  it("re-reads the autostart state when Settings opens", async () => {
    let reads = 0;
    invoke.mockImplementation((command: string) => {
      switch (command) {
        case "categories":
          return Promise.resolve(categories);
        case "autostart_status":
          reads += 1;
          return Promise.resolve({ available: true, enabled: reads > 1 });
        case "get_settings":
          return Promise.resolve({ ...DEFAULT_SETTINGS });
        case "scan_bin_timeout":
          return Promise.resolve(undefined);
        default:
          throw new Error(`unexpected command: ${command}`);
      }
    });

    render(App);
    await until(() => screen.queryByText("3 LOCATIONS") !== null);
    await until(() => reads === 1);
    expect(screen.queryByText("On")).toBeNull();

    await fireEvent.click(screen.getByRole("button", { name: "SETTINGS" }));
    await until(() => settingsDialog()?.open === true);
    await until(() => reads === 2);

    await until(() => screen.queryByText("On") !== null);
    expect(startupSwitch().checked).toBe(true);
  });

  it("does not let a late autostart read overwrite a fresh toggle", async () => {
    const staleRead = deferred<AutostartStatus>();
    let reads = 0;
    invoke.mockImplementation((command: string) => {
      switch (command) {
        case "categories":
          return Promise.resolve(categories);
        case "autostart_status":
          reads += 1;
          return reads === 1
            ? Promise.resolve({ available: true, enabled: false })
            : staleRead.promise;
        case "get_settings":
          return Promise.resolve({ ...DEFAULT_SETTINGS });
        case "set_autostart":
          return Promise.resolve({ available: true, enabled: true });
        case "scan_bin_timeout":
          return Promise.resolve(undefined);
        default:
          throw new Error(`unexpected command: ${command}`);
      }
    });

    render(App);
    await until(() => screen.queryByText("3 LOCATIONS") !== null);
    await until(() => reads === 1);

    // Opening starts a refresh that is still in flight.
    await fireEvent.click(screen.getByRole("button", { name: "SETTINGS" }));
    await until(() => settingsDialog()?.open === true);
    await until(() => reads === 2);

    const startup = startupSwitch();
    await until(() => startup.getAttribute("aria-disabled") === "false");
    await fireEvent.click(startup);
    await until(() => screen.queryByText("On") !== null);

    // The read that started before the toggle resolves last and is dropped.
    staleRead.resolve({ available: true, enabled: false });
    await flush();
    await flush();

    expect(startup.checked).toBe(true);
    expect(screen.getByText("On")).toBeTruthy();
  });

  it("reverts the autostart toggle and shows the error when the write fails", async () => {
    const write = deferred<AutostartStatus>();
    invoke.mockImplementation((command: string) => {
      switch (command) {
        case "categories":
          return Promise.resolve(categories);
        case "autostart_status":
          return Promise.resolve({ available: true, enabled: false });
        case "get_settings":
          return Promise.resolve({ ...DEFAULT_SETTINGS });
        case "set_autostart":
          return write.promise;
        case "scan_bin_timeout":
          return Promise.resolve(undefined);
        default:
          throw new Error(`unexpected command: ${command}`);
      }
    });

    render(App);
    await until(() => screen.queryByText("3 LOCATIONS") !== null);
    await fireEvent.click(screen.getByRole("button", { name: "SETTINGS" }));
    await until(() => settingsDialog()?.open === true);

    const startup = startupSwitch();
    await until(() => startup.getAttribute("aria-disabled") === "false");
    await fireEvent.click(startup);

    await until(() => screen.getByText("Saving...") !== null);
    expect(startup.checked).toBe(true);

    write.reject("access denied");

    await until(() => screen.queryByText("access denied") !== null);
    await until(() => startup.checked === false);
    expect(screen.queryByText("Saving...")).toBeNull();
    expect(screen.getByText("Off")).toBeTruthy();
  });
});
