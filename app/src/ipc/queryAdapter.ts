// The query block's IPC surface (contracts/ipc.rs: `query`, event `index://status`), behind the same
// mockable seam as `linkAdapter.ts`. `index://changed` reaches the block through the editor's existing
// link subscription.

import type { UnlistenFn } from "@tauri-apps/api/event";

import { onIndexStatus, query } from "./client";
import type { IndexStatus } from "./generated/IndexStatus";
import type { QueryAnswer } from "./generated/QueryAnswer";
import type { QueryArgs } from "./generated/QueryArgs";

export interface QueryIpcAdapter {
  /** `query(args) -> Result<QueryAnswer, IpcError>`. */
  query(args: QueryArgs): Promise<QueryAnswer>;
  onIndexStatus(handler: (status: IndexStatus) => void): Promise<UnlistenFn>;
}

export const defaultQueryIpc: QueryIpcAdapter = { query, onIndexStatus };
