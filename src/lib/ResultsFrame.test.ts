import { afterEach, beforeAll, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/svelte";
import type { ComponentProps } from "svelte";
import ResultsFrame from "./ResultsFrame.svelte";
import { formatBytes } from "./format";
import type { CategoryInfo, CleanResult, ScanItem, ScanResult } from "./types";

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
  {
    category_id: "recycle_bin",
    bytes: 500_000,
    files: 2,
    skipped: 0,
    errors: [],
    pending: false,
  },
];

/** A result whose Recycle Bin row is still being measured. */
function pendingBinResult(): ScanResult {
  const pendingItems = items.map((item) =>
    item.category_id === "recycle_bin"
      ? { ...item, bytes: 0, pending: true }
      : item,
  );
  return {
    items: pendingItems,
    total_bytes: pendingItems.reduce((sum, item) => sum + item.bytes, 0),
    total_files: 17,
    duration_ms: 1234,
    scanned_at_ms: 111,
    cancelled: false,
  };
}

function result(): ScanResult {
  return {
    items,
    total_bytes: items.reduce((sum, item) => sum + item.bytes, 0),
    total_files: 17,
    duration_ms: 1234,
    scanned_at_ms: 111,
    cancelled: false,
  };
}

/** A recycle-only clean result with a chosen moved file count. */
function movedCleanResult(moved: number): CleanResult {
  return {
    dry_run: false,
    moved,
    failed: 0,
    permanent_deleted: 0,
    skipped: 0,
    bytes_moved: moved * 100,
    log_path: "",
    categories: [
      {
        category_id: "user_temp",
        bytes: moved * 100,
        files: moved,
        moved,
        failed: 0,
        permanent_deleted: 0,
        skipped: 0,
        bytes_moved: moved * 100,
        bytes_permanent: 0,
        permanent_by_setting: false,
        permanent: false,
        errors: [],
      },
    ],
    aborted: false,
  };
}

function permanentCleanResult(): CleanResult {
  return {
    dry_run: false,
    moved: 10,
    failed: 0,
    permanent_deleted: 5,
    skipped: 0,
    bytes_moved: 1_234_000,
    log_path: "",
    categories: [
      {
        category_id: "user_temp",
        bytes: 1_234_000,
        files: 10,
        moved: 10,
        failed: 0,
        permanent_deleted: 0,
        skipped: 0,
        bytes_moved: 1_234_000,
        bytes_permanent: 0,
        permanent_by_setting: false,
        permanent: false,
        errors: [],
      },
      {
        category_id: "chrome_cache",
        bytes: 987_000,
        files: 5,
        moved: 0,
        failed: 0,
        permanent_deleted: 5,
        skipped: 0,
        bytes_moved: 0,
        bytes_permanent: 987_000,
        permanent_by_setting: true,
        permanent: false,
        errors: [],
      },
    ],
    aborted: false,
  };
}

type Props = ComponentProps<typeof ResultsFrame>;

function props(overrides: Partial<Props> = {}): Props {
  return {
    phase: "results",
    categories,
    result: result(),
    selected: items.map((item) => item.category_id),
    progress: {},
    progressCompleted: 3,
    progressTotal: 3,
    currentCategory: null,
    currentCategoryId: null,
    binTimedOut: false,
    errorText: "",
    locationCount: 3,
    dryRun: false,
    settingsReady: true,
    settingsBlocked: false,
    permanentRegenerable: true,
    cleanResult: null,
    cleanProgress: null,
    cleanError: "",
    onToggle: () => {},
    onCancel: () => {},
    onRescan: () => {},
    onRetry: () => {},
    onToggleDryRun: () => {},
    onRequestConfirm: () => true,
    onConfirmClean: () => {},
    onBackToResults: () => {},
    onOpenSettings: () => {},
    ...overrides,
  };
}

function heroValue(container: HTMLElement): string {
  return container.querySelector("output")?.textContent?.trim() ?? "";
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

function checkbox(name: string): HTMLInputElement {
  return screen.getByRole("checkbox", { name }) as HTMLInputElement;
}

function row(name: string): HTMLLabelElement {
  const label = checkbox(name).closest("label");
  if (!label) {
    throw new Error(`no row rendered for ${name}`);
  }
  return label;
}

function sizeOf(name: string): string {
  return row(name).querySelector(".size")?.textContent?.trim() ?? "";
}

describe("ResultsFrame", () => {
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

  afterEach(() => {
    cleanup();
  });

  it("shows the sum of the checked rows and drops a row from the headline when it is unchecked", async () => {
    const onToggle = vi.fn();
    const selected = items.map((item) => item.category_id);
    const total = items.reduce((sum, item) => sum + item.bytes, 0);

    const { container, rerender } = render(ResultsFrame, {
      props: props({ selected, onToggle }),
    });

    expect(heroValue(container)).toBe(formatBytes(total));

    await fireEvent.click(checkbox("Chrome cache"));
    expect(onToggle).toHaveBeenCalledWith("chrome_cache");

    await rerender({ selected: selected.filter((id) => id !== "chrome_cache") });
    expect(heroValue(container)).toBe(formatBytes(total - 987_000));
  });

  it("renders a pending Recycle Bin row as measuring with a disabled checkbox", () => {
    render(ResultsFrame, {
      props: props({ result: pendingBinResult() }),
    });

    expect(row("Recycle Bin").textContent).toContain("measuring…");
    expect(sizeOf("Recycle Bin")).toBe("…");
    expect(checkbox("Recycle Bin").disabled).toBe(true);
  });

  it("renders a timed-out Recycle Bin row as not measured with a disabled checkbox", () => {
    render(ResultsFrame, {
      props: props({
        result: pendingBinResult(),
        binTimedOut: true,
        selected: ["user_temp", "chrome_cache"],
      }),
    });

    expect(row("Recycle Bin").textContent).toContain("not measured");
    expect(sizeOf("Recycle Bin")).toBe("—");
    expect(checkbox("Recycle Bin").disabled).toBe(true);
  });

  it("dims rows while the clean phase runs", () => {
    render(ResultsFrame, {
      props: props({ phase: "cleaning" }),
    });

    expect(row("Temporary files").classList.contains("dimmed")).toBe(true);
    expect(checkbox("Temporary files").disabled).toBe(true);
  });

  it("disables SETTINGS while a clean runs or the settings are not loaded", async () => {
    const { rerender } = render(ResultsFrame, {
      props: props({ phase: "results" }),
    });
    const settings = screen.getByRole("button", {
      name: "SETTINGS",
    }) as HTMLButtonElement;
    expect(settings.disabled).toBe(false);

    await rerender({ settingsReady: false });
    expect(settings.disabled).toBe(true);

    // A settings write during a real clean must not relabel the run.
    await rerender({ settingsReady: true, phase: "cleaning" });
    expect(settings.disabled).toBe(true);
  });

  it("ignores a second FREE while the confirmation request is pending", async () => {
    const pending = deferred<boolean>();
    const onRequestConfirm = vi.fn(() => pending.promise);
    render(ResultsFrame, {
      props: props({
        selected: ["user_temp", "chrome_cache"],
        onRequestConfirm,
      }),
    });

    const free = screen.getByRole("button", { name: /^free/i });
    await fireEvent.click(free);
    await fireEvent.click(free);

    expect(onRequestConfirm).toHaveBeenCalledTimes(1);

    pending.resolve(true);
    await vi.waitFor(() =>
      expect(document.querySelector("dialog")?.open).toBe(true),
    );
  });

  it("does not tag a permanent-safe category with no files as permanent", async () => {
    const empty = result();
    empty.items = empty.items.map((item) =>
      item.category_id === "chrome_cache"
        ? { ...item, bytes: 0, files: 0 }
        : item,
    );
    render(ResultsFrame, {
      props: props({
        result: empty,
        selected: ["user_temp", "chrome_cache"],
      }),
    });

    await fireEvent.click(screen.getByRole("button", { name: /^free/i }));
    await vi.waitFor(() => expect(document.querySelector("dialog")?.open).toBe(true));

    const rows = Array.from(
      document.querySelectorAll("dialog .items li"),
    ).map((item) => item.textContent?.replace(/\s+/g, " ").trim());
    const chrome = rows.find((row) => row?.startsWith("Chrome cache"));
    expect(chrome).toContain("RECYCLE BIN");
    expect(chrome).not.toContain("PERMANENT");
  });

  it("lists which categories are permanent and which are recycled before a clean", async () => {
    const onRequestConfirm = vi.fn(() => true);
    render(ResultsFrame, {
      props: props({
        selected: ["user_temp", "chrome_cache"],
        onRequestConfirm,
      }),
    });

    await fireEvent.click(
      screen.getByRole("button", { name: /^free/i }),
    );

    expect(onRequestConfirm).toHaveBeenCalledTimes(1);
    await vi.waitFor(() => expect(document.querySelector("dialog")?.open).toBe(true));
    const labels = Array.from(
      document.querySelectorAll("dialog .items li"),
    ).map((item) => item.textContent?.replace(/\s+/g, " ").trim());

    expect(labels).toContain(
      `Chrome cache PERMANENT ${formatBytes(987_000)}`,
    );
    expect(labels).toContain(
      `Temporary files RECYCLE BIN ${formatBytes(1_234_000)}`,
    );
    expect(screen.getByRole("button", { name: "DELETE" })).toBeTruthy();
    expect(screen.queryByText(/cannot be restored/i)).not.toBeNull();
  });

  it("reports a setting-driven permanent clean as freed, without the bin fallback wording", () => {
    const { container } = render(ResultsFrame, {
      props: props({
        phase: "summary",
        selected: ["user_temp", "chrome_cache"],
        cleanResult: permanentCleanResult(),
      }),
    });

    expect(
      container.querySelector(".hero-label")?.textContent?.trim(),
    ).toBe("FREED");
    // Only the bytes that left the disk now; the rest is still in the bin.
    expect(heroValue(container)).toBe(formatBytes(987_000));
    const subline =
      container.querySelector(".hero-subline")?.textContent ?? "";
    expect(subline).toContain(`${formatBytes(987_000)} freed now`);
    expect(subline).toContain(
      `${formatBytes(1_234_000)} can be freed by emptying the Recycle Bin`,
    );
    const warning =
      container.querySelector(".summary-warning")?.textContent ?? "";
    expect(warning).toContain("in regenerable categories");
    expect(warning).toContain("permanently deleted and cannot be restored");
    expect(warning).not.toContain("because the Recycle Bin could not hold");
  });

  it("separates permanent and recycled bytes in a mixed dry run", () => {
    const clean = permanentCleanResult();
    clean.dry_run = true;
    clean.moved = 0;
    clean.permanent_deleted = 0;
    clean.bytes_moved = 0;
    for (const category of clean.categories) {
      category.moved = 0;
      category.permanent_deleted = 0;
      category.bytes_permanent = 0;
    }

    const { container } = render(ResultsFrame, {
      props: props({
        phase: "summary",
        selected: ["user_temp", "chrome_cache"],
        cleanResult: clean,
      }),
    });

    expect(
      container.querySelector(".hero-label")?.textContent?.trim(),
    ).toBe("WOULD CLEAN");
    const subline =
      container.querySelector(".hero-subline")?.textContent ?? "";
    expect(subline).toContain(
      `${formatBytes(987_000)} would be deleted permanently`,
    );
    expect(subline).toContain(
      `${formatBytes(1_234_000)} would move to the Recycle Bin`,
    );
  });

  it("pluralizes the moved file count", () => {
    const { container, rerender } = render(ResultsFrame, {
      props: props({
        phase: "summary",
        selected: ["user_temp"],
        cleanResult: movedCleanResult(1),
      }),
    });

    const subline = () =>
      container.querySelector(".hero-subline")?.textContent ?? "";
    expect(subline()).toContain("1 file moved");
    expect(subline()).not.toContain("1 files");

    rerender({
      phase: "summary",
      selected: ["user_temp"],
      cleanResult: movedCleanResult(2),
    });
    expect(subline()).toContain("2 files moved");
  });

  it("shows the settings error and keeps the clean entry available for a retry", () => {
    render(ResultsFrame, {
      props: props({ settingsBlocked: true }),
    });

    const free = screen.getByRole("button", {
      name: /^free/i,
    }) as HTMLButtonElement;
    // App retries the read on this click; ResultsFrame only shows the error.
    expect(free.disabled).toBe(false);
    expect(
      screen.getByText(/Settings could not be read/i),
    ).toBeTruthy();
  });
});
