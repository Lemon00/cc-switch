import type { QueryClient } from "@tanstack/react-query";
import type {
  DeleteSessionOptions,
  SessionSourceScan,
} from "@/lib/api/sessions";
import type { SessionMeta } from "@/types";
import { sessionKeys } from "./sessions";

const bodyQueryRoots = new Set<string>([
  sessionKeys.messages()[0],
  sessionKeys.transcript()[0],
  sessionKeys.blockContents()[0],
]);
const sourceKey = (providerId: string, sourcePath: string) =>
  JSON.stringify([providerId, sourcePath]);
const sessionKey = (
  session: Pick<SessionMeta, "providerId" | "sessionId" | "sourcePath">,
) =>
  JSON.stringify([session.providerId, session.sessionId, session.sourcePath]);

/** Apply only confirmed deletes, discarding older reads before changing the list. */
export async function removeDeletedSessions(
  client: QueryClient,
  deleted: readonly DeleteSessionOptions[],
): Promise<SessionMeta[]> {
  if (deleted.length === 0) return [];
  const ids = new Set(deleted.map(sessionKey));
  const sources = new Set(
    deleted.map((session) => sourceKey(session.providerId, session.sourcePath)),
  );
  await client.cancelQueries({ queryKey: ["sessions"] });
  const removed: SessionMeta[] = [];
  const seen = new Set<string>();
  const filter = (rows: SessionMeta[]) =>
    rows.filter((session) => {
      if (session.sourcePath != null && ids.has(sessionKey(session))) {
        const key = sessionKey(session);
        if (!seen.has(key)) {
          seen.add(key);
          removed.push(session);
        }
        return false;
      }
      return true;
    });
  client.setQueriesData<SessionMeta[] | SessionSourceScan>(
    { queryKey: ["sessions"] },
    (current) =>
      !current
        ? current
        : Array.isArray(current)
          ? filter(current)
          : { ...current, sessions: filter(current.sessions) },
  );
  // One pass for the whole batch; removeQueries also cancels pending body reads.
  client.removeQueries({
    predicate: ({ queryKey }) =>
      typeof queryKey[0] === "string" &&
      bodyQueryRoots.has(queryKey[0]) &&
      typeof queryKey[1] === "string" &&
      typeof queryKey[2] === "string" &&
      sources.has(sourceKey(queryKey[1], queryKey[2])),
  });
  return removed;
}
