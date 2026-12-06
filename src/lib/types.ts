/** Payloads shared with the Rust commands in `src-tauri/src/commands.rs`. */

/**
 * Registry size used before the `categories` command resolves. The live count
 * always wins; this only keeps the idle line and pre-scan denominator honest.
 */
export const DEFAULT_CATEGORY_COUNT = 10;

export type Risk = "safe" | "caution";

export interface CategoryInfo {
  id: string;
  name: string;
  description: string;
  risk: Risk;
  default_selected: boolean;
}

export interface ScanItem {
  category_id: string;
  bytes: number;
  files: number;
  skipped: number;
  errors: string[];
}

export interface ScanResult {
  items: ScanItem[];
  total_bytes: number;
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
}

export interface CleanRequest {
  category_ids: string[];
  dry_run: boolean;
  confirmed: boolean;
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
