import { sessionsApi } from "@/lib/api/sessions";
import { buildTurnIndex, buildTurns } from "@/lib/sessions/turns";
import type {
  ContentRef,
  ImageRef,
  SessionMessage,
  TranscriptChunk,
} from "@/types";
import {
  useInfiniteQuery,
  useQuery,
  useQueryClient,
} from "@tanstack/react-query";
import { useEffect, useMemo, useRef, useState } from "react";
/**
 * 会话阅读页的数据层：
 * 分块流式读取会话、按需取块全文、图片转 Blob URL。
 */
export const sessionKeys = {
  messages: (providerId?: string, sourcePath?: string) =>
    ["sessionMessages", providerId, sourcePath] as const,
  transcript: (providerId?: string, sourcePath?: string) =>
    ["sessionTranscript", providerId, sourcePath] as const,
  blockContent: (providerId?: string, sourcePath?: string, ref?: ContentRef) =>
    [
      "sessionBlockContent",
      providerId,
      sourcePath,
      ref ? stableKey(ref) : null,
    ] as const,
  blockContents: (providerId?: string, sourcePath?: string) =>
    ["sessionBlockContent", providerId, sourcePath] as const,
};
/** 键顺序无关的序列化：ContentRef / ImageRef 做 query key、缓存 key 用 */
export const stableKey = (value: unknown): string => {
  if (Array.isArray(value)) return `[${value.map(stableKey).join(",")}]`;
  if (value && typeof value === "object") {
    const entries = Object.entries(value as Record<string, unknown>)
      .filter(([, item]) => item !== undefined)
      .sort(([a], [b]) => (a < b ? -1 : 1))
      .map(([key, item]) => `${JSON.stringify(key)}:${stableKey(item)}`);
    return `{${entries.join(",")}}`;
  }
  return JSON.stringify(value);
};
// ─── 一次性读取（旧接口，复制整段等场景） ─────────────────────────────────
export const useSessionMessagesQuery = (
  providerId?: string,
  sourcePath?: string,
) => {
  return useQuery<SessionMessage[]>({
    queryKey: sessionKeys.messages(providerId, sourcePath),
    queryFn: async () => sessionsApi.getMessages(providerId!, sourcePath!),
    enabled: Boolean(providerId && sourcePath),
    staleTime: 30 * 1000,
    gcTime: 0,
  });
};
// ─── 分块流式读取 ─────────────────────────────────────────────────────────
export type TranscriptHeader = Extract<
  TranscriptChunk,
  {
    type: "header";
  }
>;
export interface TranscriptState {
  header: TranscriptHeader | null;
  messages: SessionMessage[];
  /** 已收到 Done（或回退到一次性读取） */
  done: boolean;
  payloadBytes?: number;
  imageRevision?: number;
}
export const EMPTY_TRANSCRIPT: TranscriptState = {
  header: null,
  messages: [],
  done: false,
};
// Each stream owns its chunks. Snapshots share immutable chunk arrays; flatten
// only when a consumer actually reads messages (or once at completion).
interface TranscriptPage {
  previous?: TranscriptPage;
  start: number;
  rows: SessionMessage[];
}
class TranscriptAccumulator {
  private tail?: TranscriptPage;
  length = 0;
  append(start: number, incoming: SessionMessage[], total: number) {
    if (
      !Number.isSafeInteger(start) ||
      start < 0 ||
      start > this.length ||
      start + incoming.length > total
    )
      throw new Error("Invalid transcript message offset or count");
    let tail = this.tail;
    if (start < this.length) {
      while (tail && tail.start >= start) tail = tail.previous;
      if (tail && start < tail.start + tail.rows.length)
        tail = { ...tail, rows: tail.rows.slice(0, start - tail.start) };
    }
    this.tail = incoming.length
      ? { previous: tail, start, rows: incoming }
      : tail;
    this.length = start + incoming.length;
  }
  snapshot(header: TranscriptHeader): TranscriptState {
    const { tail, length } = this;
    let flat: SessionMessage[] | undefined;
    return {
      header,
      done: false,
      get messages() {
        if (!flat) {
          flat = new Array<SessionMessage>(length);
          for (let page = tail; page; page = page.previous)
            for (let i = 0; i < page.rows.length; ++i)
              flat[page.start + i] = page.rows[i];
        }
        return flat;
      },
    };
  }
}
function reduceChunk(
  state: TranscriptState,
  chunk: TranscriptChunk,
  buffer: TranscriptAccumulator,
): TranscriptState {
  switch (chunk.type) {
    case "header":
      if (state.header || !Number.isSafeInteger(chunk.total) || chunk.total < 0)
        throw new Error("Invalid transcript header");
      return { ...state, header: chunk };
    case "messages":
      if (!state.header)
        throw new Error("Invalid transcript message offset or count");
      buffer.append(chunk.start, chunk.messages, state.header.total);
      return buffer.snapshot(state.header);
    case "done":
      if (!state.header || buffer.length !== state.header.total)
        throw new Error("Incomplete transcript");
      return { ...state, done: true, payloadBytes: chunk.payloadBytes };
    case "error":
      throw new Error(chunk.message);
  }
}
/** Standalone immutable reducer (including overlapping chunks). */
export function applyTranscriptChunk(
  state: TranscriptState,
  chunk: TranscriptChunk,
): TranscriptState {
  const buffer = new TranscriptAccumulator();
  if (state.header) buffer.append(0, state.messages, state.header.total);
  return reduceChunk(state, chunk, buffer);
}
/** 命令返回后再等 Done 的宽限时间：Channel 消息与命令返回值不保证先后 */
export const TRANSCRIPT_DONE_GRACE_MS = 3000;
/** 分块之间最多等待两分钟；旧接口回退也使用同一等待上限。 */
export const TRANSCRIPT_INVOKE_TIMEOUT_MS = 120000;
/** 旧后端（没有 stream_session_messages）回退：一次性读取 + 前端自算轮次索引 */
const loadTranscriptOnce = async (
  providerId: string,
  sourcePath: string,
): Promise<TranscriptState> => {
  const messages = await sessionsApi.getMessages(providerId, sourcePath);
  return {
    header: {
      type: "header",
      total: messages.length,
      turns: buildTurnIndex(buildTurns(messages)),
      cached: false,
      parseMs: 0,
    },
    messages,
    done: true,
  };
};
/**
 * 读取整份会话：每收到一个 chunk 回调一次累积状态，Done 后 resolve。
 * 仅旧后端没有流式命令时回退到 get_session_messages。
 */
export const loadTranscript = async (
  providerId: string,
  sourcePath: string,
  onProgress?: (state: TranscriptState) => void,
  signal?: AbortSignal,
): Promise<TranscriptState> => {
  signal?.throwIfAborted();
  let state = EMPTY_TRANSCRIPT;
  let buffer: TranscriptAccumulator | undefined = new TranscriptAccumulator();
  let received = false;
  let active = true;
  let failure: unknown;
  let settle: () => void = () => {};
  const finished = new Promise<void>((resolve) => {
    settle = resolve;
  });
  let timer: ReturnType<typeof setTimeout> | undefined;
  let invokeTimer: ReturnType<typeof setTimeout> | undefined;
  let abort = () => {};
  const aborted = new Promise<never>((_, reject) => {
    abort = () => {
      active = false;
      reject(signal?.reason ?? new DOMException("Aborted", "AbortError"));
    };
    signal?.addEventListener("abort", abort, { once: true });
  });
  let timedOut = false;
  let rejectTimeout!: (error: Error) => void;
  const invokePendingTimeout = new Promise<never>((_, reject) => {
    rejectTimeout = reject;
  });
  const armTimeout = () => {
    clearTimeout(invokeTimer);
    invokeTimer = setTimeout(() => {
      active = false;
      timedOut = true;
      rejectTimeout(
        new Error("Transcript stream timed out waiting for backend"),
      );
    }, TRANSCRIPT_INVOKE_TIMEOUT_MS);
  };
  armTimeout();
  const streamPromise = sessionsApi.streamMessages(
    providerId,
    sourcePath,
    (chunk) => {
      if (!active) return;
      received = true;
      if (invokeTimer !== undefined) {
        clearTimeout(invokeTimer);
        invokeTimer = undefined;
      }
      try {
        state = reduceChunk(state, chunk, buffer!);
        onProgress?.(state);
        if (state.done) {
          active = false;
          settle();
        } else {
          armTimeout();
        }
      } catch (error) {
        active = false;
        failure = error;
        settle();
      }
    },
  );
  try {
    try {
      await Promise.race([
        streamPromise,
        aborted,
        finished,
        invokePendingTimeout,
      ]);
    } catch (error) {
      active = false;
      // 超时/中止后原 stream 可能仍在跑；吞掉后续 reject，避免未处理 rejection
      void streamPromise.catch(() => undefined);
      const message = error instanceof Error ? error.message : String(error);
      const missingCommand = /unknown command|command\b.*\bnot found/i.test(
        message,
      );
      if (!received && !timedOut && !signal?.aborted && missingCommand) {
        armTimeout();
        return await Promise.race([
          loadTranscriptOnce(providerId, sourcePath),
          aborted,
          invokePendingTimeout,
        ]);
      }
      throw error;
    }
    await Promise.race([
      finished,
      aborted,
      new Promise<void>((resolve) => {
        timer = setTimeout(resolve, TRANSCRIPT_DONE_GRACE_MS);
      }),
    ]);
    if (failure) throw failure;
    if (!state.done)
      throw new Error("Transcript stream timed out before completion");
    return state;
  } finally {
    active = false;
    clearTimeout(timer);
    clearTimeout(invokeTimer);
    signal?.removeEventListener("abort", abort);
    // Native IPC may outlive cancellation. Its callback must not retain the
    // transcript or the query observer after this request has settled.
    buffer = undefined;
    state = EMPTY_TRANSCRIPT;
    onProgress = undefined;
  }
};
export interface SessionTranscriptResult {
  imageRevision?: number;
  header: TranscriptHeader | null;
  messages: SessionMessage[];
  /** 正在接收首份数据（后台刷新不算） */
  isStreaming: boolean;
  progress: {
    loaded: number;
    total: number | null;
  };
  isLoading: boolean;
  isError: boolean;
  error: unknown;
  refetch: () => Promise<unknown>;
}
// Unique across query eviction/reopen too; no map of previously visited sessions is retained.
let nextImageRevision = 0;
/** 首包立即展示，后续分块合并发布；后台刷新成功前保持旧快照。 */
export const useSessionTranscript = (
  providerId?: string,
  sourcePath?: string,
): SessionTranscriptResult => {
  const queryClient = useQueryClient();
  const queryKey = sessionKeys.transcript(providerId, sourcePath);
  const query = useQuery<TranscriptState>({
    queryKey,
    queryFn: async ({ signal }) => {
      const previous = queryClient.getQueryData<TranscriptState>(queryKey);
      const live = !previous?.done;
      const imageRevision = ++nextImageRevision;
      let timer: ReturnType<typeof setTimeout> | undefined;
      let pending: TranscriptState | undefined;
      let first = true;
      const flush = () => {
        timer = undefined;
        if (pending && !signal.aborted)
          queryClient.setQueryData(queryKey, { ...pending, imageRevision });
        pending = undefined;
      };
      let loaded: TranscriptState;
      try {
        loaded = await loadTranscript(
          providerId!,
          sourcePath!,
          live
            ? (state) => {
                if (signal.aborted || state.done) return;
                if (first) {
                  first = false;
                  queryClient.setQueryData(queryKey, {
                    ...state,
                    imageRevision,
                  });
                  return;
                }
                pending = state;
                timer ??= setTimeout(flush, 16);
              }
            : undefined,
          signal,
        );
      } finally {
        clearTimeout(timer);
        pending = undefined;
      }
      if (!signal.aborted) {
        // References are offsets/row IDs, so their text can change without the
        // key changing. Discard all pages together before reading them again.
        await queryClient.resetQueries({
          queryKey: sessionKeys.blockContents(providerId, sourcePath),
        });
      }
      return {
        ...loaded,
        imageRevision,
      };
    },
    enabled: Boolean(providerId && sourcePath),
    staleTime: 30 * 1000,
    gcTime: 0,
  });
  const data = query.data ?? EMPTY_TRANSCRIPT;
  return {
    header: data.header,
    imageRevision: data.imageRevision ?? 0,
    messages: data.messages,
    isStreaming: query.isFetching && !data.done,
    progress: {
      loaded: data.messages.length,
      total: data.header?.total ?? null,
    },
    isLoading: query.isLoading,
    isError: query.isError,
    error: query.error,
    refetch: query.refetch,
  };
};
// ─── 块全文 ───────────────────────────────────────────────────────────────
/** 单次取的字符数（§5.1 默认 512KB） */
export const BLOCK_PAGE_CHARS = 512 * 1024;
/** 前端累计到 2M Unicode 字符停止加载，与后端分页口径一致。 */
export const BLOCK_MAX_CHARS = 2 * 1024 * 1024;
export interface BlockContentResult {
  text: string;
  totalLen: number | null;
  /** 还能「加载更多」 */
  hasMore: boolean;
  /** 已到 2MB 上限但后面还有内容 */
  tooLarge: boolean;
  loadMore: () => void;
  isLoading: boolean;
  isFetchingMore: boolean;
  error: unknown;
}
/** get_session_block_content：按需取全文，分页「加载更多」，结果永不过期 */
export const useBlockContent = (
  providerId: string | undefined,
  sourcePath: string | undefined,
  ref: ContentRef | undefined,
  options: {
    enabled?: boolean;
  } = {},
): BlockContentResult => {
  const query = useInfiniteQuery({
    queryKey: sessionKeys.blockContent(providerId, sourcePath, ref),
    queryFn: ({ pageParam }) =>
      sessionsApi.getBlockContent(providerId!, sourcePath!, ref!, {
        offset: pageParam,
        limit: Math.min(BLOCK_PAGE_CHARS, BLOCK_MAX_CHARS - pageParam),
      }),
    initialPageParam: 0,
    // The backend cursor is an absolute Unicode scalar offset. Never rescan old pages.
    getNextPageParam: (last, _pages, offset) =>
      last.truncated &&
      last.nextOffset !== undefined &&
      last.nextOffset > offset &&
      last.nextOffset < BLOCK_MAX_CHARS
        ? last.nextOffset
        : undefined,
    enabled:
      Boolean(providerId && sourcePath && ref) && options.enabled !== false,
    staleTime: Infinity,
    // A single expanded block can hold megabytes. Release it when its last
    // reader unmounts instead of retaining every visited block for five minutes.
    gcTime: 0,
  });
  const pages = query.data?.pages ?? [];
  const text = useMemo(() => pages.map((page) => page.text).join(""), [pages]);
  const last = pages[pages.length - 1];
  return {
    text,
    totalLen: last?.totalLen ?? null,
    hasMore: Boolean(query.hasNextPage),
    tooLarge: Boolean(last?.truncated) && !query.hasNextPage,
    loadMore: () => {
      void query.fetchNextPage();
    },
    isLoading: query.isLoading,
    isFetchingMore: query.isFetchingNextPage,
    error: query.error,
  };
};
// ─── 图片 ─────────────────────────────────────────────────────────────────
/** Blob URL 缓存上限（§6.3：LRU 32 张） */
export const SESSION_IMAGE_CACHE_SIZE = 32;
/** Bound retained bytes as well as image count; visible images remain pinned. */
export const SESSION_IMAGE_CACHE_BYTES = 16 * 1024 * 1024;
interface CachedImage {
  url: string;
  refs: number;
  bytes: number;
}
const imageCache = new Map<string, CachedImage>();
let imageCacheBytes = 0;
const imageLoads = new Map<string, Promise<string>>();
/** 每张图还在等加载结果、尚未占用的等待方个数；有等待方的图不淘汰 */
const imageWaiters = new Map<string, number>();
/** 每次 clearSessionImageCache 递增，防止在途请求完成后把过期 Blob URL 回写进缓存 */
let imageCacheGeneration = 0;
const startWaiting = (key: string) =>
  imageWaiters.set(key, (imageWaiters.get(key) ?? 0) + 1);
const stopWaiting = (key: string) => {
  const left = (imageWaiters.get(key) ?? 0) - 1;
  if (left > 0) imageWaiters.set(key, left);
  else imageWaiters.delete(key);
};
/**
 * 超出上限时按最久未用淘汰没人在用的图并 revoke。
 * 加载完、等待方还没来得及占用的图也算在用（几张图同时加载完时会互相淘汰）
 */
const evictImages = () => {
  for (const [key, entry] of imageCache) {
    if (
      imageCache.size <= SESSION_IMAGE_CACHE_SIZE &&
      imageCacheBytes <= SESSION_IMAGE_CACHE_BYTES
    )
      return;
    if (entry.refs > 0 || imageWaiters.has(key)) continue;
    URL.revokeObjectURL(entry.url);
    imageCacheBytes -= entry.bytes;
    imageCache.delete(key);
  }
};
const loadImageUrl = (
  key: string,
  providerId: string,
  sourcePath: string,
  image: ImageRef,
) => {
  let pending = imageLoads.get(key);
  if (!pending) {
    const gen = imageCacheGeneration;
    const req = sessionsApi
      .getImage(providerId, sourcePath, image)
      .then((bytes) => {
        if (gen !== imageCacheGeneration) return "";
        const existing = imageCache.get(key);
        if (existing) return existing.url;
        if (!imageWaiters.has(key)) return "";
        const url = URL.createObjectURL(
          new Blob([bytes], { type: image.mediaType }),
        );
        imageCache.set(key, { url, refs: 0, bytes: bytes.byteLength });
        imageCacheBytes += bytes.byteLength;
        evictImages();
        return url;
      })
      .finally(() => {
        if (imageLoads.get(key) === req) {
          imageLoads.delete(key);
        }
      });
    pending = req;
    imageLoads.set(key, pending);
  }
  return pending;
};
/** 取出并占用缓存项（移到 LRU 末尾） */
const acquireImage = (key: string) => {
  const entry = imageCache.get(key);
  if (!entry) return undefined;
  imageCache.delete(key);
  imageCache.set(key, { ...entry, refs: entry.refs + 1 });
  return entry.url;
};
const releaseImage = (key: string) => {
  const entry = imageCache.get(key);
  if (entry) entry.refs = Math.max(0, entry.refs - 1);
  evictImages();
};
/** 清空图片缓存并 revoke 全部 Blob URL（离开阅读页、测试用） */
export const clearSessionImageCache = () => {
  imageCacheGeneration += 1;
  imageCache.forEach((entry) => URL.revokeObjectURL(entry.url));
  imageCache.clear();
  imageCacheBytes = 0;
  imageLoads.clear();
  imageWaiters.clear();
};
export interface SessionImageResult {
  url: string | null;
  isLoading: boolean;
  error: unknown;
}
/**
 * get_session_image → Blob URL。enabled 交给调用方（进入视口才开，规则 13）；
 * 同一张图多处使用共享一个 URL，卸载后留在 LRU 里，被淘汰时才 revoke。
 */
export const useSessionImage = (
  providerId: string | undefined,
  sourcePath: string | undefined,
  image: ImageRef | undefined,
  options: {
    enabled?: boolean;
    revision?: number;
  } = {},
): SessionImageResult => {
  const enabled =
    Boolean(providerId && sourcePath && image) && options.enabled !== false;
  const identity = image
    ? JSON.stringify([providerId, sourcePath, stableKey(image)])
    : "";
  const key = JSON.stringify([identity, options.revision ?? 0]);
  // The displayed thumbnail/lightbox keeps its old generation pinned until the
  // new bytes arrive. A different source or image must never display that URL.
  const held = useRef<{
    key: string;
    identity: string;
    url: string;
    generation: number;
  } | null>(null);
  const releaseHeld = () => {
    const old = held.current;
    held.current = null;
    if (old?.generation === imageCacheGeneration) releaseImage(old.key);
  };
  useEffect(() => () => releaseHeld(), [enabled, identity]);
  const [state, setState] = useState<{
    key: string;
    result: SessionImageResult;
  }>({
    key: "",
    result: { url: null, isLoading: false, error: null },
  });
  useEffect(() => {
    if (!enabled) {
      setState({
        key: "",
        result: { url: null, isLoading: false, error: null },
      });
      return;
    }
    const publish = (result: SessionImageResult) => setState({ key, result });
    const generation = imageCacheGeneration;
    let cancelled = false;
    let waiting = false;
    const stop = () => {
      if (!waiting || generation !== imageCacheGeneration) return;
      waiting = false;
      stopWaiting(key);
    };
    const take = () => {
      const url = acquireImage(key);
      releaseHeld();
      if (url) held.current = { key, identity, url, generation };
      publish({ url: url ?? null, isLoading: false, error: null });
    };
    if (imageCache.has(key)) {
      take();
    } else {
      publish({
        url: held.current?.identity === identity ? held.current.url : null,
        isLoading: true,
        error: null,
      });
      waiting = true;
      startWaiting(key);
      loadImageUrl(key, providerId!, sourcePath!, image!).then(
        () => {
          if (generation !== imageCacheGeneration) return;
          stop();
          // 已卸载就不占用；不再等它了，补一次淘汰以免超出上限
          if (cancelled) evictImages();
          else take();
        },
        (error: unknown) => {
          if (generation !== imageCacheGeneration) return;
          stop();
          if (!cancelled) {
            releaseHeld();
            publish({ url: null, isLoading: false, error });
          }
        },
      );
    }
    return () => {
      cancelled = true;
      stop();
    };
    // image 内容已体现在 key 里
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [enabled, key]);
  if (!enabled) return { url: null, isLoading: false, error: null };
  return state.key === key
    ? state.result
    : {
        url:
          held.current?.identity === identity &&
          held.current?.generation === imageCacheGeneration
            ? held.current.url
            : null,
        isLoading: true,
        error: null,
      };
};
