import { useQuery } from "@tanstack/react-query";
import {
  ArrowDown,
  CornerDownLeft,
  X,
} from "lucide-react";
import {
  useCallback,
  useMemo,
  useRef,
  useState,
} from "react";
import {
  modelLabel,
  tidyModelName,
  type Harness,
  type SwarmDetail,
  type SwarmMember,
} from "@/api/api";
import { autoDir } from "@/utils/i18n";
import { m } from "@/paraglide/messages.js";
import type { TabOpenIntent } from "@/utils/tabPreview";
import { useSwarmComposer } from "@/hooks/useSwarmComposer";
import { useSwarmFeedScroll } from "@/hooks/useSwarmFeedScroll";
import { useSwarmMentionCompletion } from "@/hooks/useSwarmMentionCompletion";
import { useSwarmReadTracking } from "@/hooks/useSwarmReadTracking";
import { useWorkspace } from "@/hooks/useWorkspace";
import { ComposerEditor, type ChipSource, type ComposerEditorHandle } from "@/components/chat/ComposerEditor";
import type { OpenFile } from "@/components/files/FileReference";
import { ModelMark } from "@/components/settings/HarnessLogo";
import { ChatImageScope, MentionContext } from "@/components/files/Md";
import { swarmMention } from "./MentionChip";
import { Button, IconButton, LoadingRow, Spinner, Tooltip } from "@/components/ui";
import { cn } from "@/components/ui/cn";
import { AgentShapeMark } from "./AgentShapeMark";
import type { SwarmPostJumpTarget } from "./SwarmBoardContext";
import { asAgentShape, memberModelName, memberToneClasses } from "@/utils/swarmConfig";
import { SwarmIcon } from "./SwarmIcon";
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

  const membersByIdRef = useRef(membersById);
  membersByIdRef.current = membersById;
  const membersByNameRef = useRef(membersByName);
  membersByNameRef.current = membersByName;
  const onInspectMemberRef = useRef(onInspectMember);
  onInspectMemberRef.current = onInspectMember;
  const onOpenExperimentRef = useRef(onOpenExperiment);
  onOpenExperimentRef.current = onOpenExperiment;
  const onOpenFileRef = useRef(onOpenFile);
  onOpenFileRef.current = onOpenFile;
  const onOpenRunRef = useRef(onOpenRun);
  onOpenRunRef.current = onOpenRun;
  const onOpenDirectorRef = useRef(onOpenDirector);
  onOpenDirectorRef.current = onOpenDirector;

  const inspectMemberById = useCallback((memberId: string, jump?: SwarmPostJumpTarget) => {
    const target = membersByIdRef.current.get(memberId);
    if (target) onInspectMemberRef.current(target, jump);
  }, []);

  const openExperimentStable = useCallback((experimentId: string, runId?: string) => {
    onOpenExperimentRef.current(experimentId, runId);
  }, []);

  const openFileStable = useCallback<OpenFile>((path, line, exp, ref, intent) => {
    onOpenFileRef.current?.(path, line, exp, ref, intent);
  }, []);

  const openRunStable = useCallback((runId: string, intent: TabOpenIntent) => {
    onOpenRunRef.current?.(runId, intent);
  }, []);

  const openDirectorStable = useCallback((jump?: SwarmPostJumpTarget) => {
    onOpenDirectorRef.current?.(jump);
  }, []);

  const renderSwarmMention = useCallback((token: string) => swarmMention(token, membersByNameRef.current, {
    inspect: (member) => onInspectMemberRef.current(member),
    openDirector: () => onOpenDirectorRef.current?.(),
  }), []);

  const {
    feedRef,
    feedInnerRef,
    virtualizer,
    atBottom,
    pendingBelow,
    highlightedId,
    handleFeedScroll,
    stickToBottom,
    scrollToBottom,
    scrollToMessage,
  } = useSwarmFeedScroll({ swarmId: swarm.id, posts, focusedPost });
  const { firstUnreadPost, unreadDividerRef, markAsReadStable } =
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
                  const member = post.authorMemberId ? membersById.get(post.authorMemberId) : undefined;
                  const isFirstUnread = firstUnreadPost?.id === post.id;
                  const replyTarget = post.replyToPostId ? postsById.get(post.replyToPostId) : undefined;
                  const replyMember = replyTarget?.authorMemberId ? membersById.get(replyTarget.authorMemberId) : undefined;
                  const runOwner = post.meta?.ownerMemberId ? membersById.get(post.meta.ownerMemberId) : undefined;
                  const runReviewer = post.meta?.reviewerMemberId ? membersById.get(post.meta.reviewerMemberId) : undefined;
                  const linkedQuestion = post.meta?.questionId ? questionsById.get(post.meta.questionId) : undefined;
                  const prettyModelName = member
                    ? (prettyModelByMember.get(member.id) ?? tidyModelName(modelLabel(member.model)))
                    : undefined;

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
                        isFirstUnread={isFirstUnread}
                        isHighlighted={highlightedId === post.id}
                        unreadDividerRef={isFirstUnread ? unreadDividerRef : undefined}
                        memberId={member?.id}
                        memberName={member?.name}
                        memberShape={member?.shape}
                        memberTone={member?.tone}
                        memberModel={member?.model}
                        memberHarness={member?.harness}
                        prettyModelName={prettyModelName}
                        replyTargetId={replyTarget?.id}
                        replyAuthorKind={replyTarget?.authorKind}
                        replyMemberName={replyMember?.name}
                        replyMemberShape={replyMember?.shape}
                        replyMemberTone={replyMember?.tone}
                        replyPreview={
                          replyTarget
                            ? (replyTarget.meta?.slug
                              ? `${replyTarget.meta.slug} · ${replyTarget.meta.summary ?? replyTarget.body}`
                              : replyTarget.body)
                            : undefined
                        }
                        runOwnerId={runOwner?.id}
                        runOwnerName={runOwner?.name}
                        runOwnerShape={runOwner?.shape}
                        runOwnerTone={runOwner?.tone}
                        runReviewerId={runReviewer?.id}
                        runReviewerName={runReviewer?.name}
                        runReviewerShape={runReviewer?.shape}
                        runReviewerTone={runReviewer?.tone}
                        question={linkedQuestion}
                        swarmPaused={swarm.status === "paused"}
                        onInspectMemberById={inspectMemberById}
                        onOpenExperiment={openExperimentStable}
                        onOpenFile={onOpenFile ? openFileStable : undefined}
                        onOpenRun={onOpenRun ? openRunStable : undefined}
                        onOpenDirector={onOpenDirector ? openDirectorStable : undefined}
                        onOpenQuestion={onOpenQuestion}
                        onJumpToMessage={scrollToMessage}
                        onReply={handleReplyPost}
                        onMarkRead={markAsReadStable}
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

        {!atBottom && (
          <div className="pointer-events-none absolute inset-x-0 bottom-3 z-20 flex justify-center px-4">
            <Button
              type="button"
              size="compact"
              variant="default"
              onClick={() => scrollToBottom("smooth")}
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
              <div
                role="listbox"
                aria-label={m.swarm_mention_action()}
                className="absolute inset-x-0 bottom-full z-40 mb-1.5 max-h-60 overflow-y-auto rounded-xl border border-border bg-background p-1.5 shadow-menu"
              >
                {mentionOptions.map((option, idx) => {
                  const active = idx === mentionIndex;
                  const tones = option.member ? memberToneClasses(option.member.tone) : null;
                  return (
                    <button
                      key={option.handle}
                      type="button"
                      role="option"
                      aria-selected={active}
                      onMouseDown={(event) => {
                        event.preventDefault();
                        applyMentionOption(option);
                      }}
                      onMouseEnter={() => setMentionIndex(idx)}
                      className={cn(
                        "flex w-full cursor-pointer items-center gap-2 rounded-lg px-2 py-1.5 text-start text-xs transition-colors duration-100 ease-standard",
                        active ? "bg-surface text-text" : "text-subtext hover:bg-surface/60",
                      )}
                    >
                      {option.member ? (
                        <AgentShapeMark
                          shape={asAgentShape(option.member.shape)}
                          size={12}
                          className={tones?.toneClass}
                        />
                      ) : (
                        <SwarmIcon size={12} className="shrink-0 text-ink-amber" />
                      )}
                      <span
                        className={cn(
                          "font-medium",
                          option.member ? tones?.toneClass : "text-ink-amber",
                        )}
                      >
                        {autoDir(option.handle)}
                      </span>
                      {option.member ? (
                        <span className="inline-flex min-w-0 items-center gap-1 truncate text-subtext">
                          <ModelMark model={{ id: option.member.model }} harness={option.member.harness} size={11} />
                          <span className="truncate">{autoDir(option.prettyModel ?? option.member.model)}</span>
                        </span>
                      ) : (
                        <span className="truncate text-2xs text-muted">
                          {m.swarm_mention_all_description()}
                        </span>
                      )}
                      {option.member && (
                        <span
                          className={cn(
                            "ms-auto size-1.5 shrink-0 rounded-full",
                            option.member.busy ? "bg-accent-green" : "bg-border-strong",
                          )}
                          aria-hidden="true"
                        />
                      )}
                    </button>
                  );
                })}
              </div>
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
