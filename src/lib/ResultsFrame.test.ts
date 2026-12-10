import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/svelte";
import type { ComponentProps } from "svelte";
import ResultsFrame from "./ResultsFrame.svelte";
import { formatBytes } from "./format";
import type { CategoryInfo, ScanItem, ScanResult } from "./types";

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
    cleanResult: null,
    cleanProgress: null,
    cleanError: "",
    onToggle: () => {},
    onCancel: () => {},
    onRescan: () => {},
    onRetry: () => {},
    onToggleDryRun: () => {},
    onConfirmClean: () => {},
    onBackToResults: () => {},
    onOpenSettings: () => {},
    ...overrides,
  };
}

function heroValue(container: HTMLElement): string {
  return container.querySelector("output")?.textContent?.trim() ?? "";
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
});
