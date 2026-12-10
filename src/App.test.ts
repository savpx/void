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
    permanent_safe: false,
  },
  {
    id: "chrome_cache",
    name: "Chrome cache",
    description: "Chrome web cache",
    risk: "safe",
    default_selected: true,
    permanent_safe: true,
  },
  {
    id: "recycle_bin",
    name: "Recycle Bin",
    description: "Everything in the Recycle Bin",
    risk: "caution",
    default_selected: false,
    permanent_safe: false,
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

function warningDialog(): HTMLDialogElement | null {
  return document.querySelector(
    'dialog[aria-labelledby="permanent-warning-title"]',
  );
}

function cleanDialog(): HTMLDialogElement | null {
  return document.querySelector(
    'dialog[aria-labelledby="clean-dialog-title"]',
  );
}

function understand(): HTMLButtonElement | null {
  return screen.queryByRole("button", {
    name: /i understand/i,
  }) as HTMLButtonElement | null;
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

  it("waits for the settings read and never resets the loaded values", async () => {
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
        case "save_settings":
          return Promise.resolve(undefined);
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

    // The settings read is pending: cleaning is unavailable, so no clean can
    // start with a mode the app cannot confirm.
    const primary = () =>
      screen.getByRole("button", {
        name: /^(free|preview)/i,
      }) as HTMLButtonElement;
    expect(primary().disabled).toBe(true);
    await fireEvent.click(primary());
    expect(cleanDialog()?.open).not.toBe(true);

    // The real values arrive late and are used as they are, not replaced by
    // defaults.
    finishLoad({
      ...DEFAULT_SETTINGS,
      dry_run_default: true,
      permanent_delete_regenerable: false,
      permanent_delete_ack: true,
      log_retention_days: 90,
    });
    await until(() => primary().disabled === false);
    expect(
      screen
        .getByRole("checkbox", { name: "DRY RUN" })
        .closest("label")
        ?.classList.contains("on"),
    ).toBe(true);

    await fireEvent.click(screen.getByRole("button", { name: "SETTINGS" }));
    await until(() => settingsDialog()?.open === true);
    expect(
      (screen.getByLabelText(/keep logs/i) as HTMLInputElement).value,
    ).toBe("90");
    expect(
      (
        screen.getByRole("checkbox", {
          name: /permanent delete/i,
        }) as HTMLInputElement
      ).checked,
    ).toBe(false);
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
          return Promise.resolve({
            ...DEFAULT_SETTINGS,
            permanent_delete_ack: true,
          });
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
          name: /^delete$/i,
        }) !== null,
    );
    await fireEvent.click(screen.getByRole("button", { name: /^delete$/i }));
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

  /** The standard scan mock with an explicit acknowledgement state. */
  function mockCleanRun(
    settings: Partial<Settings>,
    overrides: Record<string, () => Promise<unknown>> = {},
  ) {
    // The command layer is stateful: the ack and a save change what the next
    // read returns, which is exactly what the UI must follow.
    let stored: Settings = { ...DEFAULT_SETTINGS, ...settings };
    invoke.mockImplementation((command: string, args?: unknown) => {
      if (overrides[command]) {
        return overrides[command]();
      }
      switch (command) {
        case "categories":
          return Promise.resolve(categories);
        case "autostart_status":
          return Promise.resolve({ ...DEFAULT_AUTOSTART });
        case "get_settings":
          return Promise.resolve(stored);
        case "save_settings":
          stored = (args as { settings: Settings }).settings;
          return Promise.resolve(undefined);
        case "acknowledge_permanent_delete":
          stored = { ...stored, permanent_delete_ack: true };
          return Promise.resolve(stored);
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
  }

  async function scanToResults() {
    render(App);
    await until(() => screen.queryByText("3 LOCATIONS") !== null);
    await fireEvent.click(
      screen.getByRole("button", { name: "Scan for reclaimable space" }),
    );
    await until(() => binCheckbox() !== null);
  }

  it("warns once before the first permanent clean and saves the acknowledgement first", async () => {
    mockCleanRun({});
    await scanToResults();

    await fireEvent.click(screen.getByRole("button", { name: /^free/i }));
    await until(() => warningDialog()?.open === true);

    expect(warningDialog()?.textContent).toContain("Delete permanently?");
    expect(warningDialog()?.textContent).toContain("Chrome cache");
    expect(warningDialog()?.textContent).not.toContain("Temporary files");
    expect(cleanDialog()?.open).not.toBe(true);

    await fireEvent.click(understand()!);
    await until(() =>
      invoke.mock.calls.some(
        ([command]) => command === "acknowledge_permanent_delete",
      ),
    );

    // The command takes no snapshot: it changes only the acknowledgement and
    // returns the reloaded settings.
    expect(
      invoke.mock.calls.find(
        ([command]) => command === "acknowledge_permanent_delete",
      )?.[1],
    ).toBeUndefined();
    expect(
      invoke.mock.calls.some(([command]) => command === "save_settings"),
    ).toBe(false);

    // The confirmation dialog opens only after the acknowledgement is stored.
    await until(() => cleanDialog()?.open === true);
    expect(warningDialog()?.open).toBe(false);

    // Cancelling that dialog and pressing FREE again does not warn twice.
    await fireEvent.click(
      cleanDialog()!.querySelector<HTMLButtonElement>(".secondary")!,
    );
    await until(() => cleanDialog()?.open === false);
    await fireEvent.click(screen.getByRole("button", { name: /^free/i }));
    await until(() => cleanDialog()?.open === true);
    expect(warningDialog()?.open).not.toBe(true);
    expect(
      invoke.mock.calls.filter(([command]) => command === "clean").length,
    ).toBe(0);
  });

  it("does not warn again once the acknowledgement is stored", async () => {
    mockCleanRun({ permanent_delete_ack: true });
    await scanToResults();

    await fireEvent.click(screen.getByRole("button", { name: /^free/i }));

    await until(() => cleanDialog()?.open === true);
    expect(warningDialog()?.open).not.toBe(true);
  });

  it("never shows the permanent warning for a dry run", async () => {
    mockCleanRun({ dry_run_default: true });
    await scanToResults();

    await fireEvent.click(screen.getByRole("button", { name: /^preview/i }));

    await until(() => cleanDialog()?.open === true);
    expect(warningDialog()?.open).not.toBe(true);
    expect(
      cleanDialog()!.querySelector(".confirm")?.textContent,
    ).toContain("RUN PREVIEW");
  });

  it("aborts the clean when the permanent warning is cancelled", async () => {
    mockCleanRun({});
    await scanToResults();

    await fireEvent.click(screen.getByRole("button", { name: /^free/i }));
    await until(() => warningDialog()?.open === true);
    await fireEvent.click(
      warningDialog()!.querySelector<HTMLButtonElement>(".secondary")!,
    );

    await until(() => warningDialog()?.open === false);
    expect(cleanDialog()?.open).not.toBe(true);
    expect(
      invoke.mock.calls.some(([command]) => command === "clean"),
    ).toBe(false);
    expect(screen.getByRole("button", { name: /^free/i })).toBeTruthy();
  });

  it("does not start a clean when saving the acknowledgement fails", async () => {
    mockCleanRun(
      {},
      {
        acknowledge_permanent_delete: () =>
          Promise.reject("could not save settings"),
      },
    );
    await scanToResults();

    await fireEvent.click(screen.getByRole("button", { name: /^free/i }));
    await until(() => warningDialog()?.open === true);
    await fireEvent.click(understand()!);

    await until(
      () => screen.queryByText("could not save settings") !== null,
    );
    expect(warningDialog()?.open).toBe(true);
    expect(cleanDialog()?.open).not.toBe(true);
    expect(
      invoke.mock.calls.some(([command]) => command === "clean"),
    ).toBe(false);
  });

  it("keeps the warning open when a deferred acknowledgement fails", async () => {
    const ack = deferred<Settings>();
    mockCleanRun({}, { acknowledge_permanent_delete: () => ack.promise });
    await scanToResults();

    await fireEvent.click(screen.getByRole("button", { name: /^free/i }));
    await until(() => warningDialog()?.open === true);
    await fireEvent.click(understand()!);
    await until(() =>
      screen.queryByRole("button", { name: /saving/i }) !== null,
    );
    expect(cleanDialog()?.open).not.toBe(true);

    // The answer arrives after the click; nothing may start from it.
    ack.reject("access denied");
    await until(() => screen.queryByText("access denied") !== null);

    expect(warningDialog()?.open).toBe(true);
    expect(cleanDialog()?.open).not.toBe(true);
    expect(
      invoke.mock.calls.some(([command]) => command === "clean"),
    ).toBe(false);
    expect(
      invoke.mock.calls.some(([command]) => command === "save_settings"),
    ).toBe(false);
    // The failure is focused, so a keyboard user lands on it.
    expect(document.activeElement?.getAttribute("role")).toBe("alert");
    expect(document.activeElement?.textContent).toContain("access denied");
  });

  it("lets the user cancel the warning while the acknowledgement is slow", async () => {
    const ack = deferred<Settings>();
    mockCleanRun({}, { acknowledge_permanent_delete: () => ack.promise });
    await scanToResults();

    await fireEvent.click(screen.getByRole("button", { name: /^free/i }));
    await until(() => warningDialog()?.open === true);
    await fireEvent.click(understand()!);
    await until(() => screen.queryByText(/saving/i) !== null);

    const cancel = warningDialog()!.querySelector<HTMLButtonElement>(
      ".secondary",
    )!;
    expect(cancel.disabled).toBe(false);
    await fireEvent.click(cancel);
    await until(() => warningDialog()?.open === false);

    // The late acknowledgement must not open the clean dialog.
    ack.resolve({ ...DEFAULT_SETTINGS, permanent_delete_ack: true });
    await flush();
    await flush();
    expect(cleanDialog()?.open).not.toBe(true);
    expect(
      invoke.mock.calls.some(([command]) => command === "clean"),
    ).toBe(false);
  });

  it("cancels the slow acknowledgement with Escape", async () => {
    const ack = deferred<Settings>();
    mockCleanRun({}, { acknowledge_permanent_delete: () => ack.promise });
    await scanToResults();

    await fireEvent.click(screen.getByRole("button", { name: /^free/i }));
    await until(() => warningDialog()?.open === true);
    await fireEvent.click(understand()!);
    await until(() => screen.queryByText(/saving/i) !== null);

    await fireEvent(
      warningDialog()!,
      new Event("cancel", { cancelable: true }),
    );
    await until(() => warningDialog()?.open === false);
    ack.resolve({ ...DEFAULT_SETTINGS, permanent_delete_ack: true });
    await flush();
    await flush();
    expect(cleanDialog()?.open).not.toBe(true);
  });

  it("marks the warning as an alert dialog that describes its category list", async () => {
    mockCleanRun({});
    await scanToResults();

    await fireEvent.click(screen.getByRole("button", { name: /^free/i }));
    await until(() => warningDialog()?.open === true);

    const dialog = warningDialog()!;
    expect(dialog.getAttribute("role")).toBe("alertdialog");
    const describedBy = dialog.getAttribute("aria-describedby") ?? "";
    expect(describedBy).toContain("permanent-warning-body");
    expect(describedBy).toContain("permanent-warning-categories");
    expect(document.getElementById("permanent-warning-categories")).not.toBeNull();
    expect(dialog.textContent).toContain("cannot be restored");
  });

  it("does not warn when no permanent category is selected", async () => {
    mockCleanRun({});
    await scanToResults();

    await fireEvent.click(
      screen.getByRole("checkbox", { name: "Chrome cache" }),
    );
    await fireEvent.click(screen.getByRole("button", { name: /^free/i }));

    await until(() => cleanDialog()?.open === true);
    expect(warningDialog()?.open).not.toBe(true);
    expect(
      cleanDialog()!.querySelector(".confirm")?.textContent,
    ).toContain("MOVE TO RECYCLE BIN");
  });

  it("does not warn when the permanent setting is off", async () => {
    // The backend reads an unreadable settings file as untrusted defaults,
    // which keep permanent deletion off without failing the read.
    mockCleanRun({ permanent_delete_regenerable: false });
    await scanToResults();

    await fireEvent.click(screen.getByRole("button", { name: /^free/i }));

    await until(() => cleanDialog()?.open === true);
    expect(warningDialog()?.open).not.toBe(true);
    expect(cleanDialog()!.textContent).not.toContain("PERMANENT");
    expect(screen.queryByText(/Settings could not be read/i)).toBeNull();
  });

  it("retries a failed settings read from the clean entry", async () => {
    let reads = 0;
    mockCleanRun(
      {},
      {
        get_settings: () => {
          reads += 1;
          return reads === 1
            ? Promise.reject("transient IPC failure")
            : Promise.resolve({
                ...DEFAULT_SETTINGS,
                permanent_delete_ack: true,
              });
        },
      },
    );
    await scanToResults();

    await until(
      () => screen.queryByText(/Settings could not be read/i) !== null,
    );
    await fireEvent.click(screen.getByRole("button", { name: /^free/i }));

    await until(() => cleanDialog()?.open === true);
    expect(screen.queryByText(/Settings could not be read/i)).toBeNull();
    expect(warningDialog()?.open).not.toBe(true);
    expect(reads).toBeGreaterThanOrEqual(2);
  });

  it("follows a settings change made on disk before confirming", async () => {
    let reads = 0;
    mockCleanRun(
      { permanent_delete_ack: true },
      {
        get_settings: () => {
          reads += 1;
          // The second read is the one taken when FREE is pressed.
          return Promise.resolve(
            reads === 1
              ? { ...DEFAULT_SETTINGS, permanent_delete_ack: true }
              : {
                  ...DEFAULT_SETTINGS,
                  permanent_delete_ack: true,
                  permanent_delete_regenerable: false,
                },
          );
        },
      },
    );
    await scanToResults();

    await fireEvent.click(screen.getByRole("button", { name: /^free/i }));
    await until(() => cleanDialog()?.open === true);

    // The fresh read says the setting is off, so the dialog must not promise a
    // permanent deletion the backend would not perform.
    expect(cleanDialog()!.textContent).not.toContain("PERMANENT");
    await fireEvent.click(
      cleanDialog()!.querySelector<HTMLButtonElement>(".confirm")!,
    );
    await until(() =>
      invoke.mock.calls.some(([command]) => command === "clean"),
    );
    const call = invoke.mock.calls.find(([command]) => command === "clean");
    const request = (call?.[1] as { request: CleanRequest }).request;
    expect(request.permanent_delete_regenerable).toBe(false);
  });

  it("blocks cleaning and shows an error when the settings read fails", async () => {
    invoke.mockImplementation((command: string) => {
      switch (command) {
        case "categories":
          return Promise.resolve(categories);
        case "autostart_status":
          return Promise.resolve({ ...DEFAULT_AUTOSTART });
        case "get_settings":
          return Promise.reject("sharing violation");
        case "scan":
          return Promise.resolve(scanResult());
        case "scan_bin_timeout":
          return Promise.resolve(undefined);
        default:
          throw new Error(`unexpected command: ${command}`);
      }
    });

    await scanToResults();

    await until(
      () => screen.queryByText(/Settings could not be read/i) !== null,
    );
    const free = screen.getByRole("button", {
      name: /^free/i,
    }) as HTMLButtonElement;
    // The button stays available so the read can be retried, but the click
    // must not start a clean while the read keeps failing.
    expect(free.disabled).toBe(false);
    await fireEvent.click(free);
    await flush();
    expect(cleanDialog()?.open).not.toBe(true);
    expect(
      invoke.mock.calls.some(([command]) => command === "clean"),
    ).toBe(false);
    expect(
      screen.queryByText(/Settings could not be read/i),
    ).not.toBeNull();

    // Saving the defaults over an unreadable file would reset dry-run,
    // retention and the permanent setting, so SAVE is unavailable too.
    await fireEvent.click(screen.getByRole("button", { name: "SETTINGS" }));
    await until(() => settingsDialog()?.open === true);
    expect(
      (
        screen.getByRole("button", {
          name: "SAVE",
        }) as HTMLButtonElement
      ).disabled,
    ).toBe(true);
    expect(
      invoke.mock.calls.some(([command]) => command === "save_settings"),
    ).toBe(false);
  });
});
