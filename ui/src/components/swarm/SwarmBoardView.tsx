import { useQuery } from "@tanstack/react-query";
import { ArrowDown, CornerDownLeft, X } from "lucide-react";
import { useMemo, useRef, useState, type RefObject } from "react";
import type { Harness, SwarmDetail, SwarmMember, SwarmPost } from "@/api/api";
import { mutMarkSwarmRead } from "@/mutations/swarms";
import { autoDir } from "@/utils/i18n";
import { m } from "@/paraglide/messages.js";
import type { TabOpenIntent } from "@/utils/tabPreview";
import { useStableCallback } from "@/hooks/useStableCallback";
import { useSwarmComposer } from "./useSwarmComposer";
import { useSwarmFeedScroll } from "./useSwarmFeedScroll";
import { useSwarmMentionCompletion } from "./useSwarmMentionCompletion";
import { useWorkspace } from "@/hooks/useWorkspace";
import { ComposerEditor, type ChipSource, type ComposerEditorHandle } from "@/components/chat/ComposerEditor";
import type { OpenFile } from "@/components/files/FileReference";
import { ChatImageScope, MentionContext } from "@/components/files/Md";
import { swarmMention } from "./MentionChip";
import { Button, IconButton, LoadingRow, Spinner, Tooltip } from "@/components/ui";
import type { SwarmPostJumpTarget } from "./SwarmBoardContext";
import { memberModelName } from "@/utils/swarmConfig";
import { SwarmMentionMenu } from "./SwarmMentionMenu";
import { SwarmPingBar } from "./SwarmPingBar";
import { SwarmPostRow } from "./SwarmPostRow";
import { useYouName } from "./YouMark";

const EMPTY_HARNESSES: Harness[] = [];

const EMPTY_CHIP_SOURCE: ChipSource = {
  isCommand: () => false,
  skill: () => undefined,
  message: () => undefined,
  chat: () => undefined,
  isPath: () => false,
  attachment: () => undefined,
};

function useSwarmReadTracking({ swarm, posts, starting, composerRef, setBoardError }: {
  swarm: SwarmDetail["swarm"];
  posts: SwarmPost[];
  starting: boolean;
  composerRef: RefObject<ComposerEditorHandle | null>;
  setBoardError: (error: string | null) => void;
}) {
  const workspace = useWorkspace();
  const unreadDividerRef = useRef<HTMLDivElement>(null);
  const firstUnreadPost = useMemo(
    () => posts.find((post) => post.id > swarm.userLastReadPostId && post.authorKind !== "user") ?? null,
    [posts, swarm.userLastReadPostId],
  );
  const latestPostId = posts.at(-1)?.id ?? 0;

  const markAsRead = useStableCallback(async () => {
    if (starting || latestPostId <= swarm.userLastReadPostId) return;
    const focusedNew = unreadDividerRef.current?.contains(document.activeElement);
    try {
      await mutMarkSwarmRead.runAsHeadlessPromise(workspace, swarm.id, latestPostId, {});
      setBoardError(null);
      const focusLost = document.activeElement === document.body || unreadDividerRef.current?.contains(document.activeElement);
      if (focusedNew && focusLost) composerRef.current?.focus();
    } catch (err) {
      setBoardError(err instanceof Error ? err.message : String(err));
    }
  });

  return { firstUnreadPost, unreadDividerRef, markAsRead };
}

export function SwarmBoardView({
  detail,
  starting = false,
  focusedPost,
  onInspectMember,
  onOpenExperiment,
  onOpenFile,
  onOpenRun,
  onOpenDirector,
  onOpenQuestion,
}: {
  detail: SwarmDetail;
  starting?: boolean;
  focusedPost?: { postId: number; nonce: number } | null;
  onInspectMember: (member: SwarmMember, target?: SwarmPostJumpTarget) => void;
  onOpenExperiment: (experimentId: string, runId?: string) => void;
  onOpenFile?: OpenFile;
  onOpenRun?: (runId: string, intent: TabOpenIntent) => void;
  onOpenDirector?: (target?: SwarmPostJumpTarget) => void;
  onOpenQuestion?: (questionId: string) => void;
}) {
  const workspace = useWorkspace();
  const youName = useYouName();
  const { data: harnesses = EMPTY_HARNESSES } = useQuery(workspace.queries.getHarnessesQuery());
  const { swarm, members, posts } = detail;

  const [boardError, setBoardError] = useState<string | null>(null);

  const composerRef = useRef<ComposerEditorHandle>(null);

  const membersById = useMemo(() => new Map(members.map((item) => [item.id, item])), [members]);
  const membersByName = useMemo(
    () => new Map(members.map((item) => [item.name.toLowerCase(), item])),
    [members],
  );
  const questionsById = useMemo(
    () => new Map(detail.questions.map((item) => [item.id, item])),
    [detail.questions],
  );
  const postsById = useMemo(() => new Map(posts.map((item) => [item.id, item])), [posts]);
  const prettyModelByMember = useMemo(
    () => new Map(members.map((item) => [item.id, memberModelName(harnesses, item.harness, item.model)])),
    [harnesses, members],
  );

  const inspectMemberById = useStableCallback((memberId: string, jump?: SwarmPostJumpTarget) => {
    const member = membersById.get(memberId);
    if (member) onInspectMember(member, jump);
  });
  const openExperiment = useStableCallback(onOpenExperiment);
  const openFile = useStableCallback((...args: Parameters<OpenFile>) => onOpenFile?.(...args));
  const openRun = useStableCallback((runId: string, intent: TabOpenIntent) => onOpenRun?.(runId, intent));
  const openDirector = useStableCallback((jump?: SwarmPostJumpTarget) => onOpenDirector?.(jump));
  const renderSwarmMention = useStableCallback((token: string) => swarmMention(token, membersByName, {
    inspect: (member) => onInspectMember(member),
    openDirector: () => onOpenDirector?.(),
  }));

  const {
    feedRef,
    feedInnerRef,
    virtualizer,
    nearBottom,
    pendingBelow,
    highlightedId,
    handleFeedScroll,
    stickToBottom,
    scrollToBottom,
    scrollToMessage,
  } = useSwarmFeedScroll({ swarmId: swarm.id, posts, focusedPost });
  const { firstUnreadPost, unreadDividerRef, markAsRead } =
    useSwarmReadTracking({ swarm, posts, starting, composerRef, setBoardError });
  const { draft, setDraft, replyToId, setReplyToId, posting, sendPost, handleReplyPost } =
    useSwarmComposer({ swarmId: swarm.id, starting, composerRef, stickToBottom, scrollToBottom, setBoardError });
  const { mentionOptions, mentionIndex, setMentionIndex, applyMentionOption, handleComposerKeyDown, updateDraft } =
    useSwarmMentionCompletion({ draft, setDraft, members, prettyModelByMember, composerRef });

  const replyingPost = replyToId ? postsById.get(replyToId) : undefined;
  const replyingAuthorName = replyingPost
    ? replyingPost.authorKind === "system"
      ? "orx"
      : replyingPost.authorKind === "director"
        ? m.swarm_director()
        : replyingPost.authorKind === "user"
          ? youName
          : (membersById.get(replyingPost.authorMemberId ?? "")?.name ?? "agent")
    : "";

  return (
    <div className="@container flex min-h-0 flex-1 flex-col overflow-hidden bg-background">
      <div className="relative min-h-0 flex-1">
        <ChatImageScope projectId={swarm.projectId} sessionId={swarm.sessionId}>
          <div
            ref={feedRef}
            onScroll={handleFeedScroll}
            role="feed"
            aria-label={m.swarm_board_label()}
            className="h-full overflow-y-auto px-4 py-3"
          >
            <div className="mx-auto flex min-h-full max-w-(--container-readable) flex-col justify-end pb-2">
              <MentionContext value={renderSwarmMention}>
              <div
                ref={feedInnerRef}
                className="relative w-full"
                style={{ height: virtualizer.getTotalSize() }}
              >
                {virtualizer.getVirtualItems().map((virtualRow) => {
                  const post = posts.at(virtualRow.index);
                  if (!post) return null;
                  const member = membersById.get(post.authorMemberId ?? "");
                  const replyTo = post.replyToPostId ? postsById.get(post.replyToPostId) : undefined;

                  return (
                    <div
                      key={virtualRow.key}
                      data-index={virtualRow.index}
                      ref={virtualizer.measureElement}
                      className="absolute inset-x-0 top-0 pb-1"
                      style={{ transform: `translateY(${virtualRow.start}px)` }}
                    >
                      <SwarmPostRow
                        post={post}
                        member={member}
                        modelName={member && prettyModelByMember.get(member.id)}
                        replyTo={replyTo}
                        replyToMember={membersById.get(replyTo?.authorMemberId ?? "")}
                        runOwner={membersById.get(post.meta?.ownerMemberId ?? "")}
                        runReviewer={membersById.get(post.meta?.reviewerMemberId ?? "")}
                        question={questionsById.get(post.meta?.questionId ?? "")}
                        swarmPaused={swarm.status === "paused"}
                        isFirstUnread={firstUnreadPost?.id === post.id}
                        isHighlighted={highlightedId === post.id}
                        unreadDividerRef={unreadDividerRef}
                        onInspectMemberById={inspectMemberById}
                        onOpenExperiment={openExperiment}
                        onOpenFile={onOpenFile && openFile}
                        onOpenRun={onOpenRun && openRun}
                        onOpenDirector={onOpenDirector && openDirector}
                        onOpenQuestion={onOpenQuestion}
                        onJumpToMessage={scrollToMessage}
                        onReply={handleReplyPost}
                        onMarkRead={markAsRead}
                      />
                    </div>
                  );
                })}
              </div>
              {starting && (
                <LoadingRow className="px-3 pt-2 text-xs text-subtext">
                  <Spinner />
                  <span>{m.swarm_status_starting()}</span>
                </LoadingRow>
              )}
              </MentionContext>
            </div>
          </div>
        </ChatImageScope>

        {(!nearBottom || pendingBelow > 0) && (
          <div className="pointer-events-none absolute inset-x-0 bottom-3 z-20 flex justify-center px-4">
            <Button
              type="button"
              size="compact"
              variant="default"
              onClick={scrollToBottom}
              className="pointer-events-auto rounded-full bg-background/95 shadow-menu backdrop-blur-sm"
            >
              <ArrowDown size={13} aria-hidden="true" />
              <span>
                {pendingBelow > 0
                  ? m.swarm_jump_latest_count({ count: pendingBelow })
                  : m.swarm_jump_latest()}
              </span>
            </Button>
          </div>
        )}
      </div>

      <div className="composer shrink-0 px-4 pb-3 pt-1">
        <div className="mx-auto flex max-w-(--container-readable) flex-col gap-2">
          <SwarmPingBar
            posts={posts}
            lastReadPostId={swarm.userLastReadPostId}
            onJumpToMessage={scrollToMessage}
          />
          <div className="composer-frame relative flex flex-col min-h-0 rounded-xl bg-surface">
            {mentionOptions.length > 0 && (
              <SwarmMentionMenu
                options={mentionOptions}
                activeIndex={mentionIndex}
                onActivate={setMentionIndex}
                onChoose={applyMentionOption}
              />
            )}

            <div className="composer-box relative flex flex-col min-h-0 rounded-xl border border-border bg-background shadow-control-subtle">
              {replyingPost && (
                <div className="flex items-center justify-between gap-2 border-b border-border-variant px-3 py-1.5 text-xs text-subtext">
                  <span className="truncate">
                    {m.swarm_replying_to({ name: autoDir(replyingAuthorName) })}{" "}
                    <span className="text-muted">
                      {replyingPost.meta?.slug ? replyingPost.meta.slug : replyingPost.body}
                    </span>
                  </span>
                  <IconButton
                    type="button"
                    size="small"
                    className="size-5 shrink-0"
                    aria-label={m.chat_panel_cancel()}
                    onClick={() => setReplyToId(null)}
                  >
                    <X size={12} />
                  </IconButton>
                </div>
              )}
              {boardError && (
                <div role="alert" className="border-b border-border-variant px-3 py-1.5 text-xs text-accent-red">
                  {boardError}
                </div>
              )}
              <div className="flex min-h-0 items-end">
                <ComposerEditor
                  ref={composerRef}
                  value={draft}
                  placeholder={starting ? m.swarm_status_starting() : m.swarm_board_placeholder()}
                  plain={false}
                  readOnly={posting || starting}
                  chipSource={EMPTY_CHIP_SOURCE}
                  projectId={swarm.projectId}
                  draftKey={`swarm:${swarm.id}`}
                  resizeKey="orx:composer-height:swarm"
                  onFiles={() => {}}
                  onPaste={() => false}
                  onKeyDown={handleComposerKeyDown}
                  onChange={updateDraft}
                  onSubmit={() => void sendPost()}
                />
                <div className="flex shrink-0 items-center gap-1 p-1.5">
                  <Tooltip interactive content={m.chat_panel_send()}>
                    <IconButton
                      type="button"
                      className="send-btn"
                      variant="primary"
                      aria-label={m.chat_panel_send()}
                      disabled={starting || !draft.trim() || posting}
                      onClick={() => void sendPost()}
                    >
                      <CornerDownLeft size={16} />
                    </IconButton>
                  </Tooltip>
                </div>
              </div>
            </div>

          </div>
        </div>
      </div>
    </div>
  );
}
