import { invoke } from "@tauri-apps/api/core";
import type {
  StatusData,
  LogResponse,
  DiffResponse,
  BranchListResponse,
  StackEntry,
  StashListResponse,
  SearchResponse,
  OpLogEntry,
} from "./types";

/* ─── Error helpers ─── */

/**
 * The payload a Rust command rejects with.
 *
 * The same object the CLI prints and both HTTP servers send, not a shape
 * invented for this window. `message` is a fixed phrase per code; the authored
 * text stays in the secure log, which is why `suggestions` and `details` exist
 * at all and why reading only `message` is not enough.
 */
export interface CommandError {
  code: string;
  message: string;
  suggestions?: string[];
  details?: { paths?: string[]; names?: string[] };
}

/**
 * Render a rejected command into the text the error banner shows.
 *
 * This used to return `message` alone, because that was all the payload had:
 * the Rust side rejected with `LitError`'s `Display`, one fixed phrase per
 * variant. So a checkout refused because it would overwrite uncommitted work
 * appeared as "Operation failed" -- while the list of files at risk, and the
 * three ways forward, had been computed and thrown away.
 *
 * The subjects and the suggestions go on their own lines. The banner sets
 * `white-space: pre-wrap` so those newlines survive; without it this function
 * would do its work and none of it would be visible.
 */
export function errMsg(e: unknown): string {
  if (typeof e === "string") return e;
  if (e instanceof Error) return e.message;
  if (!e || typeof e !== "object") return "Unknown error";

  const err = e as Partial<CommandError>;
  if (typeof err.message !== "string") return "Unknown error";

  const lines = [err.message];
  // Paths and names are the two kinds of subject `ErrorDetails` carries, and a
  // given error raises one or the other, never both.
  const subjects = [...(err.details?.paths ?? []), ...(err.details?.names ?? [])];
  if (subjects.length > 0) {
    lines.push(subjects.join(", "));
  }
  for (const suggestion of err.suggestions ?? []) {
    lines.push(suggestion);
  }
  return lines.join("\n");
}

/* ─── Status ─── */

export async function getStatus(): Promise<StatusData> {
  return invoke<StatusData>("get_status");
}

/* ─── Branches ─── */

export async function listBranches(): Promise<BranchListResponse> {
  return invoke<BranchListResponse>("list_branches");
}

export async function createBranch(name: string): Promise<unknown> {
  return invoke("create_branch", { name });
}

export async function deleteBranch(name: string): Promise<unknown> {
  return invoke("delete_branch", { name });
}

export async function checkoutBranch(target: string): Promise<unknown> {
  return invoke("checkout_branch", { target });
}

/* ─── Log ─── */

export async function getLog(count?: number): Promise<LogResponse> {
  return invoke<LogResponse>("get_log", { count: count ?? null });
}

/* ─── Diff ─── */

export async function getDiff(staged: boolean = false): Promise<DiffResponse> {
  return invoke<DiffResponse>("get_diff", { staged });
}

/* ─── Commit ─── */

export async function createCommit(message: string): Promise<unknown> {
  return invoke("create_commit", { message });
}

/* ─── Stage ─── */

export async function stageFiles(paths: string[]): Promise<unknown> {
  return invoke("stage_files", { paths });
}

/* ─── Stash ─── */

export async function stashSave(message?: string): Promise<unknown> {
  return invoke("stash_save", { message: message ?? null });
}

export async function stashList(): Promise<StashListResponse> {
  return invoke<StashListResponse>("stash_list");
}

export async function stashPop(): Promise<unknown> {
  return invoke("stash_pop");
}

export async function stashApply(index?: number): Promise<unknown> {
  return invoke("stash_apply", { index: index ?? null });
}

export async function stashDrop(index?: number): Promise<unknown> {
  return invoke("stash_drop", { index: index ?? null });
}

/* ─── Undo ─── */

export async function undoList(): Promise<{ entries: OpLogEntry[] }> {
  return invoke("undo_list");
}

export async function undoUndo(): Promise<unknown> {
  return invoke("undo_undo");
}

export async function undoRedo(): Promise<unknown> {
  return invoke("undo_redo");
}

/* ─── Stack ─── */

export async function stackList(): Promise<{ stacks: StackEntry[] }> {
  return invoke("stack_list");
}

/* ─── Search ─── */

export async function searchCommits(query: string): Promise<SearchResponse> {
  return invoke<SearchResponse>("search_commits", { query });
}

/* ─── Amend / Reword ─── */

export async function amendCommit(message?: string): Promise<unknown> {
  return invoke("amend_commit", { message: message ?? null });
}

export async function rewordCommit(message: string): Promise<unknown> {
  return invoke("reword_commit", { message });
}
