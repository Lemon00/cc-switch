import { QueryClient } from "@tanstack/react-query";
import { afterEach, describe, expect, it } from "vitest";
import { removeDeletedSessions } from "@/lib/query/sessionCache";
import { sessionKeys } from "@/lib/query/sessions";
import type { SessionMeta } from "@/types";

const session = (providerId: string, sourcePath: string) => ({
  providerId,
  sessionId: "same-id",
  sourcePath,
});
const clients: QueryClient[] = [];
const makeClient = () => {
  const client = new QueryClient({
    defaultOptions: { queries: { retry: false } },
  });
  clients.push(client);
  return client;
};
afterEach(() => clients.splice(0).forEach((client) => client.clear()));

describe("removeDeletedSessions", () => {
  it("cancels older list and body reads so late results cannot restore deleted sessions", async () => {
    const client = makeClient();
    const removed = session("claude", "/a");
    const kept = session("claude", "/b");
    const before = [removed, kept];
    client.setQueryData(["sessions"], before);
    let resolveList!: (value: SessionMeta[]) => void;
    let resolveBody!: (value: unknown) => void;
    const listRead = client
      .fetchQuery({
        queryKey: ["sessions"],
        queryFn: () =>
          new Promise<SessionMeta[]>((resolve) => {
            resolveList = resolve;
          }),
      })
      .catch(() => undefined);
    const key = sessionKeys.transcript(removed.providerId, removed.sourcePath);
    const bodyRead = client
      .fetchQuery({
        queryKey: key,
        queryFn: () =>
          new Promise((resolve) => {
            resolveBody = resolve;
          }),
      })
      .catch(() => undefined);

    expect(await removeDeletedSessions(client, [removed])).toEqual([removed]);
    expect(client.getQueryData(["sessions"])).toEqual([kept]);
    resolveList(before);
    resolveBody({ messages: ["old body"] });
    await Promise.all([listRead, bodyRead]);
    expect(client.getQueryData(["sessions"])).toEqual([kept]);
    expect(client.getQueryCache().find({ queryKey: key })).toBeUndefined();
  });

  it("cleans all body variants only for successful sources, preserving other apps, paths and queries", async () => {
    const client = makeClient();
    const removed = session("claude", "/same");
    const failed = session("claude", "/failed");
    const otherApp = session("codex", "/same");
    const differentId = { ...removed, sessionId: "other-id" };
    client.setQueryData(["sessions"], [removed, failed, otherApp, differentId]);
    const keys = (item: typeof removed) => [
      sessionKeys.messages(item.providerId, item.sourcePath),
      sessionKeys.transcript(item.providerId, item.sourcePath),
      ...[0, 100].map((offset) =>
        sessionKeys.blockContent(item.providerId, item.sourcePath, {
          kind: "jsonl",
          offset,
          len: 100,
          pointer: "/text",
        }),
      ),
    ];
    const removedKeys = keys(removed);
    const keptKeys = [
      ...keys(failed),
      ...keys(otherApp),
      ["unrelated", "claude", "/same"],
    ];
    [...removedKeys, ...keptKeys].forEach((key) =>
      client.setQueryData(key, "cached"),
    );

    await removeDeletedSessions(client, [removed, removed]);
    expect(client.getQueryData(["sessions"])).toEqual([
      failed,
      otherApp,
      differentId,
    ]);
    removedKeys.forEach((key) =>
      expect(client.getQueryData(key)).toBeUndefined(),
    );
    keptKeys.forEach((key) => expect(client.getQueryData(key)).toBe("cached"));
  });

  it("does not create an unused list or cancel reads when no deletion succeeded", async () => {
    const client = makeClient();
    await removeDeletedSessions(client, [session("claude", "/unused")]);
    expect(
      client.getQueryCache().find({ queryKey: ["sessions"] }),
    ).toBeUndefined();
    let resolve!: (value: SessionMeta[]) => void;
    const pending = client.fetchQuery({
      queryKey: ["sessions"],
      queryFn: () =>
        new Promise<SessionMeta[]>((done) => {
          resolve = done;
        }),
    });
    await removeDeletedSessions(client, []);
    expect(client.getQueryState(["sessions"])?.fetchStatus).toBe("fetching");
    resolve([session("claude", "/kept")]);
    await expect(pending).resolves.toHaveLength(1);
  });
});
