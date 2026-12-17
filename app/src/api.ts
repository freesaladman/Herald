import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { open } from "@tauri-apps/plugin-dialog";

export type Level = "alert" | "pane" | "ignore";
export type Severity = "critical" | "warn" | "success" | "info";
export type ActorKind = "me" | "human" | "bot" | "system";
export type PrRole =
  "author" | "reviewer" | "groupReviewer" | "commenter" | "mentioned";
export type AuthState = "unknown" | "ok" | "missing" | "invalid";

export interface ConnectionRef {
  id: string;
  provider: string;
}

export interface Actor {
  kind: ActorKind;
  id: string;
  displayName: string;
  uniqueName?: string | null;
}

export interface RepoRef {
  id: string;
  name: string;
  namespace?: string | null;
}

export interface PrRef {
  id: number;
  title: string;
  sourceBranch: string;
  targetBranch: string;
  isDraft: boolean;
  role: PrRole;
}

export interface BranchRef {
  name: string;
  shortName: string;
}

export interface RunRef {
  id: string;
  definition: string;
  sourceBranch: string;
  reason: string;
  status: string;
  result: string;
  stage?: string | null;
}

export interface DeploymentRef {
  releaseId: string;
  releaseName: string;
  definition: string;
  environment?: string | null;
  deploymentId?: string | null;
  status?: string | null;
}

export interface CommentRef {
  threadId: string;
  commentId: string;
  excerpt: string;
  threadStatus: string;
}

export interface ApprovalRef {
  id: string;
  kind: string;
  stage: string;
  status: string;
}

export interface LocalPaths {
  repoPath?: string | null;
  worktreePath?: string | null;
}

export interface IssueRef {
  id: string;
  shortId: string;
  project: string;
  level: string;
  priority: string | null;
  culprit: string | null;
  status: string;
  substatus: string | null;
  firstSeenUtc: string;
  lastSeenUtc: string;
  count: number;
  userCount: number;
}

export interface Event {
  id: string;
  type: string;
  connection: ConnectionRef;
  occurredUtc: string;
  detectedUtc: string;
  inferred: boolean;
  catchUp: boolean;
  test: boolean;
  severity: Severity;
  actor: Actor;
  alert: boolean;
  level: Level;
  viaGroup: boolean;
  title: string;
  subtitle?: string | null;
  url?: string | null;
  subjectKey: string;
  repo?: RepoRef | null;
  pr?: PrRef | null;
  branch?: BranchRef | null;
  run?: RunRef | null;
  deployment?: DeploymentRef | null;
  comment?: CommentRef | null;
  approval?: ApprovalRef | null;
  issue?: IssueRef | null;
  local?: LocalPaths | null;
  data?: unknown;
  seq?: number | null;
}

export interface Identity {
  id: string;
  displayName: string;
  uniqueName: string;
  groupIds: string[];
}

export interface ConnectionStatus {
  id: string;
  provider: string;
  authMethod: string;
  authState: AuthState;
  identity: Identity | null;
  secretLabel: string;
  disabledSources: string[];
}

export interface ConfigError {
  path: string;
  message: string;
}

export interface UiState {
  pinned: boolean;
  muted: boolean;
  snoozedUntilUtc: string | null;
  connections: ConnectionStatus[];
  configErrors: ConfigError[];
  secretsNative: boolean;
}

export interface ToastCard {
  cardId: string;
  severity: Severity;
  title: string;
  subtitle: string | null;
  count: number;
  durationMs: number;
  test: boolean;
}

export type FieldKind = "text" | "list" | "scope";

export interface FieldSpec {
  key: string;
  label: string;
  kind: FieldKind;
  required: boolean;
  placeholder?: string | null;
  help?: string | null;
  advanced?: boolean;
}

export interface ScopeOption {
  id: string;
  name: string;
}

export interface SecretSpec {
  label: string;
  help?: string | null;
}

export interface AuthMethodSpec {
  id: string;
  label: string;
  help?: string | null;
  secret?: SecretSpec | null;
}

export interface ProviderDescriptor {
  kind: string;
  displayName: string;
  fields: FieldSpec[];
  authMethods: AuthMethodSpec[];
  defaultBots: string[];
  botsHelp: string;
}

export type EventSettingValue = "off" | "ignore" | "pane" | "alert";

export interface EventTypeRow {
  type: string;
  category: string;
  sources: string[];
  setting: EventSettingValue | null;
  defaultLevel: "alert" | "pane" | "ignore";
  ruleCount: number;
  stored: number;
}

export interface EventTypes {
  provider: string;
  connectionId: string | null;
  types: EventTypeRow[];
  pausedSources: string[];
}

export interface ConnectionDraft {
  id: string;
  provider: string;
  enabled: boolean;
  authMethod: string;
  bots: string[];
  settings: Record<string, string | string[]>;
  events?: Record<string, EventSettingValue>;
}

export type MainSection = "events" | "hooks" | "settings";

export interface MainNav {
  section: MainSection;
  connection?: string | null;
  wizard?: boolean;
}

export interface FieldFilter {
  path: string;
  value: string;
}

export interface EventQuery {
  connection?: string | null;
  subjectKey?: string | null;
  afterUtc?: string | null;
  beforeUtc?: string | null;
  types?: string[];
  levels?: Level[];
  text?: string | null;
  fields?: FieldFilter[];
  unviewedOnly?: boolean;
}

export interface SubjectGroup {
  subjectKey: string;
  count: number;
  unviewed: number;
  firstUtc: string;
  lastUtc: string;
  maxSeq: number;
  latest: Event;
}

export interface ValueCount {
  value: string;
  count: number;
}

export interface RunSpec {
  default?: string[] | null;
  windows?: string[] | null;
  macos?: string[] | null;
  linux?: string[] | null;
}

export type MatchValue = string | string[];

// Mirrors the TOML, so keys stay snake_case.
export interface HookConfig {
  name: string;
  enabled: boolean;
  on: string[];
  action?: "open-url" | null;
  run?: RunSpec | null;
  match: Record<string, MatchValue>;
  cwd?: string | null;
  env: Record<string, string>;
  catch_up: boolean;
  respect_snooze: boolean;
  include_test: boolean;
  detached: boolean;
  timeout_secs: number;
  debounce_secs: number;
}

export interface HookRun {
  hook: string;
  eventId: string;
  startedUtc: string;
  finishedUtc: string | null;
  exitCode: number | null;
  error: string | null;
  stderrTail: string | null;
}

export interface HookRunRecord extends HookRun {
  id: number;
}

export interface HookRunQuery {
  hook?: string | null;
  eventId?: string | null;
  beforeId?: number | null;
  limit?: number;
}

export interface HookExplain {
  hook: string;
  enabled: boolean;
  matched: boolean;
  reason: string | null;
  argv: string[] | null;
  openUrl: string | null;
  error: string | null;
}

export interface HookMatchPreview {
  matches: Event[];
  scanned: number;
  truncated: boolean;
}

export class ApiError extends Error {
  constructor(message: string) {
    super(message);
    this.name = "ApiError";
  }
}

async function call<T>(
  command: string,
  args?: Record<string, unknown>,
): Promise<T> {
  try {
    return await invoke<T>(command, args);
  } catch (e) {
    throw new ApiError(typeof e === "string" ? e : String(e));
  }
}

export const listUnviewed = () => call<Event[]>("list_unviewed");
export const unviewedCount = () => call<number>("unviewed_count");
export const markViewed = (ids: string[]) => call<void>("mark_viewed", { ids });
export const markAllViewed = () => call<void>("mark_all_viewed");
export const activateRecord = (id: string) =>
  call<void>("activate_record", { id });
export const getUiState = () => call<UiState>("get_ui_state");
export const setPinned = (pinned: boolean) =>
  call<void>("set_pinned", { pinned });
export const listConnections = () =>
  call<ConnectionStatus[]>("list_connections");
export const setSecret = (connectionId: string, secret: string) =>
  call<void>("set_secret", { connectionId, secret });
export const clearSecret = (connectionId: string) =>
  call<void>("clear_secret", { connectionId });
export const testConnection = (connectionId: string) =>
  call<Identity>("test_connection", { connectionId });
export const listProviders = () => call<ProviderDescriptor[]>("list_providers");
export const listEventTypes = () => call<string[]>("list_event_types");
export const getEventTypes = (provider: string, connectionId?: string) =>
  call<EventTypes>("get_event_types", {
    provider,
    connectionId: connectionId ?? null,
  });
export const setConnectionEvents = (
  id: string,
  events: Record<string, EventSettingValue>,
) => call<void>("set_connection_events", { id, events });
export const getConnectionDraft = (id: string) =>
  call<ConnectionDraft>("get_connection_draft", { id });
export const testDraftConnection = (
  draft: ConnectionDraft,
  secret: string | null,
  originalId: string | null,
) => call<Identity>("test_draft_connection", { draft, secret, originalId });
export const listDraftScopes = (
  draft: ConnectionDraft,
  secret: string | null,
  originalId: string | null,
  fieldKey: string,
) =>
  call<ScopeOption[]>("list_draft_scopes", {
    draft,
    secret,
    originalId,
    fieldKey,
  });
export const saveConnection = (
  draft: ConnectionDraft,
  secret: string | null,
  originalId: string | null,
) => call<void>("save_connection", { draft, secret, originalId });
export const removeConnection = (id: string) =>
  call<void>("remove_connection", { id });
export const toastClicked = () => call<void>("toast_clicked");
export const toastHover = (hovering: boolean) =>
  call<void>("toast_hover", { hovering });
export const toastResize = (heightLogical: number) =>
  call<void>("toast_resize", { heightLogical });
export const hidePane = () => call<void>("hide_pane");

export const openMainWindow = (nav?: MainNav | null) =>
  call<void>("open_main_window", { nav: nav ?? null });
export const querySubjects = (
  query: EventQuery,
  offset: number,
  limit: number,
) => call<SubjectGroup[]>("query_subjects", { query, offset, limit });
/** Position in query_events order (newest occurred first, seq breaks ties). */
export interface EventCursor {
  occurredUtc: string;
  seq: number;
}
export const queryEvents = (
  query: EventQuery,
  before: EventCursor | null,
  limit: number,
) => call<Event[]>("query_events", { query, before, limit });
export const distinctValues = (
  connection: string | null,
  path: string,
  limit: number,
) => call<ValueCount[]>("distinct_values", { connection, path, limit });
export const getEvent = (id: string) => call<Event | null>("get_event", { id });

export const listHooks = () => call<HookConfig[]>("list_hooks");
export const getHookToml = (name: string) =>
  call<string>("get_hook_toml", { name });
export const saveHook = (hook: HookConfig, originalName: string | null) =>
  call<void>("save_hook", { hook, originalName });
export const saveHookToml = (text: string, originalName: string | null) =>
  call<void>("save_hook_toml", { text, originalName });
export const removeHook = (name: string) => call<void>("remove_hook", { name });
export const setHookEnabled = (name: string, enabled: boolean) =>
  call<void>("set_hook_enabled", { name, enabled });
export const listHookRuns = (query: HookRunQuery) =>
  call<HookRunRecord[]>("list_hook_runs", { query });
export const explainHooks = (eventId: string) =>
  call<HookExplain[]>("explain_hooks", { eventId });
export const previewRunNow = (name: string, eventId: string) =>
  call<HookExplain>("preview_run_now", { name, eventId });
export const runHookNow = (name: string, eventId: string) =>
  call<HookRun>("run_hook_now", { name, eventId });

export interface UpdateState {
  version: string | null;
  installing: boolean;
  checking: boolean;
  failed: boolean;
}

export const getUpdateState = () => call<UpdateState>("get_update_state");
export const checkForUpdates = () => call<void>("check_for_updates");
export const installUpdate = () => call<void>("install_update");

export const EVENT_UNVIEWED_CHANGED = "herald://unviewed-changed";
export const EVENT_UI_STATE = "herald://ui-state";
export const EVENT_UPDATE_STATE = "herald://update-state";
export const EVENT_TOASTS = "herald://toasts";
export const EVENT_EVENTS_APPENDED = "herald://events-appended";
export const EVENT_MAIN_NAVIGATE = "herald://main-navigate";

export const onUnviewedChanged = (
  cb: (n: number) => void,
): Promise<UnlistenFn> =>
  listen<number>(EVENT_UNVIEWED_CHANGED, (e) => cb(e.payload));
export const onUiState = (cb: (state: UiState) => void): Promise<UnlistenFn> =>
  listen<UiState>(EVENT_UI_STATE, (e) => cb(e.payload));
export const onUpdateState = (
  cb: (state: UpdateState) => void,
): Promise<UnlistenFn> =>
  listen<UpdateState>(EVENT_UPDATE_STATE, (e) => cb(e.payload));
export const onToasts = (
  cb: (cards: ToastCard[]) => void,
): Promise<UnlistenFn> =>
  listen<ToastCard[]>(EVENT_TOASTS, (e) => cb(e.payload));
export const onEventsAppended = (
  cb: (latestSeq: number) => void,
): Promise<UnlistenFn> =>
  listen<number>(EVENT_EVENTS_APPENDED, (e) => cb(e.payload));
export const onMainNavigate = (
  cb: (nav: MainNav) => void,
): Promise<UnlistenFn> =>
  listen<MainNav>(EVENT_MAIN_NAVIGATE, (e) => cb(e.payload));
export const listHookLastRuns = () =>
  call<HookRunRecord[]>("list_hook_last_runs");
export const previewHookMatches = (
  hook: HookConfig,
  sinceHours: number,
  limit: number,
) => call<HookMatchPreview>("preview_hook_matches", { hook, sinceHours, limit });
export const lastHookMatch = (name: string, sinceHours: number) =>
  call<Event | null>("last_hook_match", { name, sinceHours });
export const openConfigFile = () => call<void>("open_config_file");
export const pickDirectory = async (start?: string): Promise<string | null> =>
  open({ directory: true, multiple: false, defaultPath: start || undefined });
