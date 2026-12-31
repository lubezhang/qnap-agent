export type ProviderKind = 'openai_compat' | 'anthropic';
export type ApprovalMode = 'full' | 'ask';
export type ThinkingLevel = 'off' | 'low' | 'medium' | 'high' | 'xhigh';
export type RoutingMode = 'lead' | 'mention_only' | 'auto';
export type ThreadKind = 'direct' | 'room';
export type MessageRole = 'user' | 'assistant' | 'system' | 'activity' | 'approval' | 'question' | 'undo';

export interface ProviderRecord {
  id: string;
  name: string;
  kind: ProviderKind;
  base_url: string;
  default_model: string;
  models: string[];
  cred_alias: string;
  has_api_key: boolean;
  enabled: boolean;
  updated_at: string;
}

export interface MemoryGrant {
  peer_bot_id: string;
  categories: string[];
}

export interface BotGroup {
  name: string;
  color?: string | null;
}

export interface BotProfile {
  id: string;
  name: string;
  emoji: string;
  color: string;
  role_summary: string;
  group_name?: string | null;
  provider_id: string | null;
  model: string | null;
  thinking_level?: ThinkingLevel | null;
  approval_mode: ApprovalMode;
  allowed_tools: string[];
  allowed_roots: string[];
  memory_grants: MemoryGrant[];
  memory_enabled?: boolean;
  auto_upkeep_enabled?: boolean;
  room_capture_enabled?: boolean;
  pinned: boolean;
  hidden: boolean;
  builtin: boolean;
  created_at: string;
  updated_at: string;
}

export interface Room {
  id: string;
  name: string;
  description: string;
  group_name?: string | null;
  lead_bot_id: string;
  routing_mode: RoutingMode;
  router_provider_id?: string | null;
  router_model?: string | null;
  member_bot_ids: string[];
  thread_id: string;
  created_at: string;
  updated_at: string;
}

export interface Thread {
  id: string;
  kind: ThreadKind;
  bot_id: string | null;
  room_id: string | null;
  title: string;
  is_main: boolean;
  pinned: boolean;
  archived: boolean;
  provider_override: string | null;
  model_override: string | null;
  thinking_override?: ThinkingLevel | null;
  approval_override: ApprovalMode | null;
  context_reset_at?: string | null;
  created_at: string;
  updated_at: string;
}

export interface ChatAttachment {
  id: string;
  filename: string;
  mime_type: string;
  size: number;
  url: string;
}

export type ImageAttachment = ChatAttachment;

export interface MessageRecord {
  id: string;
  thread_id: string;
  role: MessageRole;
  bot_id: string | null;
  content: string;
  reasoning: string | null;
  metadata: Record<string, any>;
  pending_req_id: string | null;
  created_at: string;
}

export interface QuestionOption {
  id: string;
  label: string;
  description?: string | null;
}

export interface PendingRequest {
  req_id: string;
  thread_id: string;
  bot_id: string;
  assignment_id: string;
  kind: 'approval' | 'question';
  title: string;
  detail: string;
  tool_name?: string | null;
  tool_args?: any;
  options: QuestionOption[];
  multi_select: boolean;
  created_at: string;
  expires_at: string;
}

export type AssignmentStatus =
  | 'queued'
  | 'running'
  | 'needs_input'
  | 'waiting'
  | 'completed'
  | 'failed'
  | 'cancelled';

export interface TurnEvidence {
  outward: string[];
  tool_calls: number;
  steps: number;
}

export interface Assignment {
  id: string;
  thread_id: string;
  bot_id: string;
  status: AssignmentStatus;
  prompt: string;
  question_json?: any;
  evidence: TurnEvidence;
  error?: string | null;
  created_at: string;
  updated_at: string;
}

export interface UndoEntry {
  id: string;
  thread_id: string | null;
  bot_id: string;
  summary: string;
  action: any;
  reverted: boolean;
  reverted_at: string | null;
  created_at: string;
}

export interface MemoryFileView {
  path: string;
  content: string;
  hash: string;
  lines: number;
  bytes: number;
  max_lines: number | null;
  max_bytes: number;
}

export interface JournalEntry {
  id: string;
  ts: string;
  rel_path: string;
  op: string;
  before_hash: string;
  after_hash: string;
  before_text: string;
  after_text?: string;
  redacted: boolean;
}

export interface TopicSummary {
  path: string;
  name: string;
  title: string;
  description?: string | null;
  aliases: string[];
  lines: number;
  bytes: number;
}

export interface SystemPressure {
  mem_total_mb: number;
  mem_available_mb: number;
  load_1m: number;
  load_5m: number;
  load_15m: number;
  low_memory: boolean;
  threshold_mb: number;
  sampled_at: string;
}

export interface ToolSpec {
  name: string;
  description: string;
  risk: 'read_only' | 'reversible_write' | 'physical_delete' | 'privileged_exec';
  parameters: any;
}

export interface NasOverview {
  mem_total_mb: number;
  mem_available_mb: number;
  low_memory: boolean;
  load_1m: number;
  load_5m: number;
  load_15m: number;
  volumes: Array<{
    mount_point: string;
    total_gb: number;
    used_gb: number;
    avail_gb: number;
    used_pct: number;
  }>;
  disks: { status: string; source: string; detail: any };
  qpkgs: Array<{
    name: string;
    display_name?: string | null;
    version?: string | null;
    enable: boolean;
    install_path?: string | null;
    web_port?: string | null;
  }>;
  qpkg_source_available: boolean;
}

export type UpdateStage =
  | 'idle'
  | 'checking'
  | 'downloading'
  | 'verifying'
  | 'installing'
  | 'restarting'
  | 'downloaded'
  | 'failed';

export interface ReleaseInfo {
  version: string;
  tag_name: string;
  name: string;
  body: string;
  html_url: string;
  published_at: string | null;
  prerelease: boolean;
  asset_name: string;
  asset_url: string;
  asset_size: number;
  checksum_url: string | null;
}

export interface LastInstallOutcome {
  status: 'succeeded' | 'rolled_back' | 'failed' | string;
  from_version: string;
  to_version: string;
  finished_at: string;
  message: string;
}

export interface UpdaterConfigView {
  enabled: boolean;
  auto_install: boolean;
  repo: string;
  check_interval_minutes: number;
  check_interval_hours?: number;
  include_prerelease: boolean;
  mirror_prefix: string | null;
  http_proxy: string | null;
  api_base_url: string;
  has_github_token: boolean;
}

export interface UpdateConfigInput {
  enabled?: boolean;
  auto_install?: boolean;
  repo?: string;
  check_interval_minutes?: number;
  check_interval_hours?: number;
  include_prerelease?: boolean;
  mirror_prefix?: string;
  http_proxy?: string;
  github_token?: string;
  clear_github_token?: boolean;
}

export interface UpdateStatus {
  current_version: string;
  stage: UpdateStage;
  update_available: boolean;
  latest: ReleaseInfo | null;
  download_bytes: number;
  total_bytes: number;
  progress_pct: number;
  download_speed_bps?: number;
  stage_detail?: string | null;
  stage_started_at?: string | null;
  last_checked_at: string | null;
  next_check_at: string | null;
  error: string | null;
  can_self_install: boolean;
  qpkg_root: string | null;
  downloaded_path: string | null;
  last_install: LastInstallOutcome | null;
  config: UpdaterConfigView;
}

export interface BootstrapData {
  version?: string;
  providers: ProviderRecord[];
  bots: BotProfile[];
  rooms: Room[];
  groups?: BotGroup[];
  threads: Thread[];
  assignments?: Assignment[];
  routines?: RoutineRecord[];
  routine_runs?: RoutineRunRecord[];
  quick_tags?: Record<string, QuickTag[]>;
  server_timezone?: string;
  pending_requests: PendingRequest[];
  allowed_roots: string[];
  theme: 'midnight' | 'daylight';
  pressure: SystemPressure;
  tools: ToolSpec[];
  update_status?: UpdateStatus | null;
  telegram_channel?: TelegramChannelView | null;
  usage_status?: UsageBudgetStatus | null;
  latest_seq: number;
}

export interface BotTemplate {
  id: string;
  name: string;
  emoji: string;
  color: string;
  category: string;
  tagline: string;
  role_summary: string;
  group_name?: string | null;
  soul_md: string;
  approval_mode: ApprovalMode;
  recommended_tools: string[];
  recommended_apps: string[];
  tags: string[];
}

export interface BuiltinMcpService {
  id: string;
  name: string;
  description: string;
  category: string;
  icon: string;
  tools: ToolSpec[];
  enabled_bot_ids: string[];
}

export interface McpToolInfo {
  name: string;
  description: string;
  input_schema: any;
}

export interface McpServerRecord {
  id: string;
  name: string;
  description: string;
  endpoint_url: string;
  transport: string;
  cred_alias: string;
  has_auth_token: boolean;
  headers: Record<string, string>;
  enabled: boolean;
  allowed_bot_ids: string[];
  tools: McpToolInfo[];
  status: 'connected' | 'error' | 'idle' | string;
  last_error: string | null;
  last_synced_at: string | null;
  created_at: string;
  updated_at: string;
}

export interface ComposioConfigView {
  configured: boolean;
  base_url: string;
  entity_id: string;
  last_synced_at: string | null;
}

export interface ComposioAppRecord {
  toolkit_slug: string;
  display_name: string;
  category: string;
  description: string;
  icon: string;
  connected: boolean;
  connected_account_id: string | null;
  account_label: string | null;
  status: string;
  allowed_bot_ids: string[];
  tools: McpToolInfo[];
  updated_at: string;
}

export interface MediaHubConfigView {
  configured: boolean;
  base_url: string;
  username: string | null;
  server_name: string | null;
  server_version: string | null;
  status: 'unconfigured' | 'connected' | 'error' | string;
  last_error: string | null;
  last_checked_at: string | null;
}

export interface TransmissionConfigView {
  configured: boolean;
  base_url: string;
  rpc_path: string;
  username: string | null;
  has_password: boolean;
  server_version: string | null;
  rpc_version: number | null;
  download_dir: string | null;
  status: 'unconfigured' | 'connected' | 'error' | string;
  last_error: string | null;
  last_checked_at: string | null;
}

export interface PtSiteRules {
  account_link?: string;
  logged_in?: string;
  username?: string;
  level?: string;
  uploaded?: string;
  downloaded?: string;
  ratio?: string;
  bonus?: string;
  search_table?: string;
}

export interface PtProxyNodeRecord {
  id: string;
  name: string;
  scheme: 'https' | 'http' | 'socks5h' | string;
  server: string;
  port: number;
  has_auth: boolean;
  latency_ms: number | null;
  last_error: string | null;
  last_tested_at: string | null;
}

export interface PtProxySubscriptionRecord {
  configured: boolean;
  source_host: string | null;
  total_in_feed: number;
  skipped_unsupported: number;
  last_synced_at: string | null;
  last_error: string | null;
  nodes: PtProxyNodeRecord[];
}

export interface PtSiteView {
  id: string;
  name: string;
  profile: 'pthome' | 'novahd' | '52pt' | 'nexusphp' | 'unit3d' | 'tbdev' | string;
  origin: string;
  expected_account_id: string | null;
  user_agent: string | null;
  proxy_url: string | null;
  proxy_node_id: string | null;
  proxy_node_name: string | null;
  proxy_node_latency_ms: number | null;
  rules: PtSiteRules;
  enabled: boolean;
  allow_export: boolean;
  has_cookie: boolean;
  status: 'unconfigured' | 'connected' | 'error' | string;
  last_account_id: string | null;
  last_username: string | null;
  last_error: string | null;
  last_checked_at: string | null;
}

export interface PtSitesConfigView {
  configured: boolean;
  site_count: number;
  connected_count: number;
  sites: PtSiteView[];
  subscription: PtProxySubscriptionRecord;
}

export interface AppCenterOverview {
  templates: BotTemplate[];
  builtin_mcp_services: BuiltinMcpService[];
  mcp_servers: McpServerRecord[];
  media_hub_config: MediaHubConfigView;
  transmission_config: TransmissionConfigView;
  pt_sites_config: PtSitesConfigView;
  composio_config: ComposioConfigView;
  composio_apps: ComposioAppRecord[];
}

export type RoutineSchedule =
  | { type: 'once'; at: string }
  | { type: 'daily'; time: string; weekdays: number[]; timezone: string }
  | {
      type: 'interval';
      every_minutes: number;
      weekdays: number[];
      window_start?: string | null;
      window_end?: string | null;
      timezone: string;
    }
  | { type: 'cron'; expression: string; timezone: string };

export type RoutineDeliveryMode = 'target_thread' | 'dedicated_thread';

export interface RoutineRecord {
  id: string;
  name: string;
  bot_id: string;
  thread_id?: string | null;
  delivery_mode: RoutineDeliveryMode;
  schedule: RoutineSchedule;
  prompt: string;
  enabled: boolean;
  overlap: 'skip';
  continuity: boolean;
  next_run_at?: string | null;
  last_run_at?: string | null;
  last_status?: string | null;
  last_error?: string | null;
  run_count: number;
  created_by: string;
  created_at: string;
  updated_at: string;
}

export type RoutineRunStatus = 'running' | 'completed' | 'failed' | 'skipped' | 'cancelled';

export interface RoutineRunRecord {
  id: string;
  routine_id: string;
  routine_name: string;
  bot_id: string;
  thread_id: string;
  assignment_id?: string | null;
  trigger: 'schedule' | 'manual' | string;
  status: RoutineRunStatus;
  summary: string;
  error?: string | null;
  started_at: string;
  finished_at?: string | null;
}

export interface RoutinePreview {
  schedule: RoutineSchedule;
  label: string;
  timezone: string;
  next_runs: string[];
}

export interface RoutineMutationOutcome {
  routine: RoutineRecord;
  next_runs: string[];
  schedule_label: string;
  undo_id: string;
}

export type QuickTagSource = 'frequency' | 'profile' | 'hybrid';

export interface QuickTag {
  label: string;
  prompt: string;
  source: QuickTagSource;
  frequency?: number;
}

export interface ComposioToolkitCatalogItem {
  slug: string;
  name: string;
  description: string;
  category: string;
  logo?: string | null;
  no_auth: boolean;
  auth_mode: 'managed_oauth' | 'custom_token' | 'custom_oauth' | 'no_auth' | string;
  auth_schemes: string[];
  managed_schemes: string[];
  connected: boolean;
  connected_account_id?: string | null;
}

export interface ComposioToolkitSearchResult {
  items: ComposioToolkitCatalogItem[];
  next_cursor?: string | null;
}

export interface TelegramChannelView {
  configured: boolean;
  enabled: boolean;
  status: 'unconfigured' | 'pairing' | 'connected' | 'paused' | 'error' | string;
  bot_id?: number | null;
  bot_username?: string | null;
  bot_name?: string | null;
  proxy_url?: string | null;
  default_bot_id: string;
  linked: boolean;
  linked_chat_id?: number | null;
  linked_username?: string | null;
  linked_display_name?: string | null;
  linked_at?: string | null;
  pairing_code?: string | null;
  pairing_link?: string | null;
  pairing_expires_at?: string | null;
  last_error?: string | null;
  last_message_at?: string | null;
  updated_at: string;
}

export type UsageSource =
  | 'chat'
  | 'telegram'
  | 'routine'
  | 'delegation'
  | 'quick_tags'
  | 'auto_router'
  | 'memory_upkeep';

export interface LlmUsageEvent {
  id: string;
  source: UsageSource;
  bot_id: string;
  thread_id?: string | null;
  assignment_id?: string | null;
  routine_id?: string | null;
  provider_id: string;
  model: string;
  input_tokens: number;
  output_tokens: number;
  cached_input_tokens: number;
  cache_creation_tokens: number;
  total_tokens: number;
  cost_usd: number;
  estimated: boolean;
  created_at: string;
}

export interface ModelPriceOverride {
  model_pattern: string;
  input_per_million: number;
  output_per_million: number;
  cached_input_per_million?: number | null;
}

export interface UsageBudgetConfig {
  enabled: boolean;
  usd_to_cny_rate: number;
  daily_cost_limit_usd?: number | null;
  monthly_cost_limit_usd?: number | null;
  daily_token_limit?: number | null;
  routine_daily_cost_limit_usd?: number | null;
  routine_daily_call_limit?: number | null;
  per_turn_max_tokens?: number | null;
  warn_ratio: number;
  pause_background_on_warn: boolean;
  price_overrides: ModelPriceOverride[];
}

export interface UsageWindowStats {
  input_tokens: number;
  output_tokens: number;
  cached_input_tokens: number;
  cache_creation_tokens: number;
  total_tokens: number;
  cost_usd: number;
  calls: number;
  estimated_calls: number;
}

export interface UsageDailyPoint {
  date: string;
  input_tokens: number;
  output_tokens: number;
  cached_input_tokens: number;
  total_tokens: number;
  cost_usd: number;
  calls: number;
}

export interface UsageBotBreakdown {
  bot_id: string;
  bot_name: string;
  bot_emoji: string;
  total_tokens: number;
  input_tokens: number;
  output_tokens: number;
  cost_usd: number;
  calls: number;
}

export interface UsageModelBreakdown {
  provider_id: string;
  provider_name: string;
  model: string;
  total_tokens: number;
  input_tokens: number;
  output_tokens: number;
  cached_input_tokens: number;
  cost_usd: number;
  calls: number;
  priced: boolean;
}

export interface UsageSourceBreakdown {
  source: UsageSource;
  label: string;
  total_tokens: number;
  cost_usd: number;
  calls: number;
}

export interface BudgetLimitItem {
  rule: string;
  label: string;
  current: number;
  limit: number;
  ratio: number;
  unit: 'usd' | 'tokens' | 'calls' | string;
  status: 'ok' | 'warning' | 'blocked' | string;
}

export interface UsageBudgetStatus {
  level: 'ok' | 'warning' | 'blocked' | string;
  enabled: boolean;
  message?: string | null;
  today_cost_usd: number;
  today_tokens: number;
  today_calls: number;
  month_cost_usd: number;
  month_tokens: number;
  routine_today_cost_usd: number;
  routine_today_calls: number;
  usd_to_cny_rate: number;
  limits: BudgetLimitItem[];
}

export interface UsageSummary {
  days: number;
  today: UsageWindowStats;
  this_month: UsageWindowStats;
  period: UsageWindowStats;
  routine_today: UsageWindowStats;
  daily_series: UsageDailyPoint[];
  by_bot: UsageBotBreakdown[];
  by_model: UsageModelBreakdown[];
  by_source: UsageSourceBreakdown[];
  recent_events: LlmUsageEvent[];
  budget: UsageBudgetConfig;
  status: UsageBudgetStatus;
}

export interface ThreadContextStats {
  thread_id: string;
  model: string;
  used_tokens: number;
  context_limit: number;
  ratio: number;
  active_messages: number;
  total_messages: number;
  context_reset_at?: string | null;
  estimated: boolean;
}

export interface SearchMessageHit {
  thread_id: string;
  thread_title: string;
  msg_id: string;
  role: MessageRole;
  bot_id?: string | null;
  bot_name?: string | null;
  bot_emoji?: string | null;
  snippet: string;
  created_at: string;
}

export interface GlobalSearchResult {
  query: string;
  messages: SearchMessageHit[];
}

export interface MessagePageResponse {
  messages: MessageRecord[];
  context?: ThreadContextStats | null;
  has_more: boolean;
  next_cursor: string | null;
  total_count: number;
  remaining_count: number;
}

export interface ThreadPageResponse {
  threads: Thread[];
  total: number;
  page: number;
  page_size: number;
  total_pages: number;
  has_more: boolean;
}

export interface TeamExportSummary {
  bot_count: number;
  room_count: number;
  routine_count: number;
  excludes_chat_history: boolean;
  excludes_memory_files: boolean;
  excludes_credentials: boolean;
}

export interface TeamExportResponse {
  filename: string;
  markdown: string;
  summary: TeamExportSummary;
}

export interface TeamImportPreviewBot {
  source_id: string;
  target_id: string;
  name: string;
  target_name: string;
  emoji: string;
  color: string;
  role_summary: string;
  allowed_tools: string[];
  dropped_tools: string[];
  soul_chars: number;
  id_conflict: boolean;
}

export interface TeamImportPreviewRoom {
  name: string;
  routing_mode: RoutingMode;
  lead_bot_name: string;
  member_count: number;
}

export interface TeamImportPreviewRoutine {
  name: string;
  bot_name: string;
  schedule_summary: string;
  forced_paused: boolean;
}

export interface TeamImportSecurityReport {
  credentials_stripped: boolean;
  memory_excluded: boolean;
  chat_history_excluded: boolean;
  routines_forced_paused: boolean;
  suspicious_secret_hits: number;
}

export interface TeamImportPreview {
  format: string;
  bots: TeamImportPreviewBot[];
  rooms: TeamImportPreviewRoom[];
  routines: TeamImportPreviewRoutine[];
  warnings: string[];
  security: TeamImportSecurityReport;
}

export interface TeamImportApplyResult {
  created_bots: BotProfile[];
  created_rooms: Room[];
  created_routines: RoutineRecord[];
  warnings: string[];
}
