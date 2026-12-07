/** Estado ao vivo compartilhado (WebSocket aberto pelo `Shell`). */
import { createContext, useContext } from "react";
import type { Connection } from "../api/live";
import type { ChannelEvent, Live } from "../api/types";

export interface LiveStore {
  connection: Connection;
  status: Record<string, Live>;
  events: (ChannelEvent & { channel_id: string })[];
}

export const LiveCtx = createContext<LiveStore>({
  connection: "connecting",
  status: {},
  events: [],
});

export const useLiveStore = () => useContext(LiveCtx);
