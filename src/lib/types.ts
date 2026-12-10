/** Payloads shared with the Rust commands in `src-tauri/src/commands.rs`. */

/**
 * Registry size used before the `categories` command resolves. The live count
 * always wins; this only keeps the idle line and pre-scan denominator honest.
 */
export const DEFAULT_CATEGORY_COUNT = 10;

/** Matches `Settings` in `src-tauri/src/settings.rs`. */
export interface Settings {
  version: number;
  dry_run_default: boolean;
  permanent_delete_regenerable: boolean;
  permanent_delete_ack: boolean;
  log_retention_days: number;
  language: "en";
  corrupt_recovered: boolean;
}

export const DEFAULT_SETTINGS: Settings = {
  version: 2,
  dry_run_default: false,
  permanent_delete_regenerable: true,
  permanent_delete_ack: false,
  log_retention_days: 30,
  language: "en",
  corrupt_recovered: false,
};

/** Matches `AutostartStatus` in `src-tauri/src/autostart.rs`. */
export interface AutostartStatus {
  /** False in the portable build, which has no `uninstall.exe` beside it. */
  available: boolean;
  /**
   * The live `HKCU` Run value, not a value copied into settings.json.
   * `null` means the value could not be read; that is unknown, not off.
   */
  enabled: boolean | null;
}

/** The portable build: nothing is read, so nothing is known to be on. */
export const DEFAULT_AUTOSTART: AutostartStatus = {
  available: false,
  enabled: null,
};

export type Risk = "safe" | "caution";

export interface CategoryInfo {
  id: string;
  name: string;
  description: string;
  risk: Risk;
  default_selected: boolean;
  /** Files here may be permanently deleted instead of recycled. */
  permanent_safe: boolean;
}

export interface ScanItem {
  category_id: string;
  bytes: number;
  files: number;
  skipped: number;
  errors: string[];
  /** The Recycle Bin is still being measured on its own worker. */
  pending: boolean;
}

export interface ScanResult {
  items: ScanItem[];
  total_bytes: number;
  /** Filesystem files only; Recycle Bin items are shown on their own row. */
  total_files: number;
  duration_ms: number;
  scanned_at_ms: number;
  cancelled: boolean;
}

export interface ScanProgress {
  category_id: string;
  bytes: number;
  files: number;
  completed: number;
  total: number;
  /** True only when this category has finished; completed changes then. */
  finished: boolean;
}

/** `scan://recycle-bin` payload, matched to a scan by `scanned_at_ms`. */
export interface RecycleBinUpdate {
  scanned_at_ms: number;
  item: ScanItem;
}

export interface CleanRequest {
  category_ids: string[];
  dry_run: boolean;
  confirmed: boolean;
  /** The UI's belief; the backend ANDs it with the settings file. */
  permanent_delete_regenerable: boolean;
}

export interface CleanCategoryResult {
  category_id: string;
  bytes: number;
  files: number;
  moved: number;
  failed: number;
  permanent_deleted: number;
  skipped: number;
  bytes_moved: number;
  /** Bytes of every permanent deletion; never included in `bytes_moved`. */
  bytes_permanent: number;
  /** The category used the permanent path because the setting asked for it. */
  permanent_by_setting: boolean;
  permanent: boolean;
  errors: string[];
}

export interface CleanResult {
  dry_run: boolean;
  moved: number;
  failed: number;
  permanent_deleted: number;
  skipped: number;
  bytes_moved: number;
  log_path: string;
  categories: CleanCategoryResult[];
  aborted: boolean;
}

export interface CleanProgress {
  category_id: string;
  done_files: number;
  done_bytes: number;
  total_files: number;
  total_bytes: number;
}

export type ResultsPhase =
  | "scanning"
  | "results"
  | "failed"
  | "cleaning"
  | "summary"
  | "clean-failed";
