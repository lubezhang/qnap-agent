import type {
  AppCenterOverview,
  BootstrapData,
  BotProfile,
  ComposioAppRecord,
  ComposioToolkitSearchResult,
  GlobalSearchResult,
  ImageAttachment,
  JournalEntry,
  McpServerRecord,
  MemoryFileView,
  MessagePageResponse,
  MessageRecord,
  NasOverview,
  ProviderKind,
  ProviderRecord,
  QuickTag,
  Room,
  RoutineDeliveryMode,
  RoutineMutationOutcome,
  RoutinePreview,
  RoutineRecord,
  RoutineRunRecord,
  RoutineSchedule,
  RoutingMode,
  TelegramChannelView,
  Thread,
  ThreadContextStats,
  ThreadPageResponse,
  UndoEntry,
  UpdateConfigInput,
  UpdateStatus,
  UsageBudgetConfig,
  UsageBudgetStatus,
  UsageSummary,
} from '../types';

export class ApiError extends Error {
  status: number;
  body: any;
  constructor(status: number, message: string, body: any) {
    super(message);
    this.status = status;
    this.body = body;
  }
}

let unauthorizedHandler: (() => void) | null = null;
export function onUnauthorized(cb: () => void) {
  unauthorizedHandler = cb;
}

async function request<T>(url: string, init?: RequestInit): Promise<T> {
  const { headers: extraHeaders, ...restInit } = init || {};
  const resp = await fetch(url, {
    credentials: 'include',
    ...restInit,
    headers: {
      'Content-Type': 'application/json',
      ...(extraHeaders || {}),
    },
  });

  const text = await resp.text();
  let data: any = null;
  try {
    data = text ? JSON.parse(text) : null;
  } catch {
    data = { raw: text };
  }

  if (!resp.ok) {
    if (resp.status === 401 && unauthorizedHandler && !url.startsWith('/api/auth/')) {
      unauthorizedHandler();
    }
    const msg =
      resp.status === 503
        ? data?.error || 'NAS 处于低压保护中，请稍后再试'
        : data?.error || `请求失败 (HTTP ${resp.status})`;
    throw new ApiError(resp.status, msg, data);
  }
  return data as T;
}

export function newSendId(): string {
  if (typeof crypto !== 'undefined' && typeof crypto.randomUUID === 'function') {
    return crypto.randomUUID();
  }
  return `send-${Date.now()}-${Math.random().toString(36).slice(2, 10)}`;
}

export const api = {
  authStatus: () =>
    request<{ initialized: boolean; authenticated: boolean; locked_until?: string | null }>('/api/auth/status'),
  pair: (pairing_code: string, password: string) =>
    request<{ ok: boolean; token: string }>('/api/auth/pair', {
      method: 'POST',
      body: JSON.stringify({ pairing_code, password }),
    }),
  login: (password: string) =>
    request<{ ok: boolean; token: string }>('/api/auth/login', {
      method: 'POST',
      body: JSON.stringify({ password }),
    }),
  logout: () => request<{ ok: boolean }>('/api/auth/logout', { method: 'POST' }),

  bootstrap: () => request<BootstrapData>('/api/bootstrap'),
  nasOverview: () => request<NasOverview>('/api/nas/overview'),
  listAudit: (limit = 80) =>
    request<{ entries: any[]; chain_valid: boolean }>(`/api/audit?limit=${limit}`),

  upsertProvider: (input: {
    id?: string;
    name: string;
    kind: ProviderKind;
    base_url: string;
    default_model: string;
    models?: string[];
    api_key?: string;
    enabled?: boolean;
  }) =>
    request<ProviderRecord>('/api/settings/providers', {
      method: 'PUT',
      body: JSON.stringify(input),
    }),
  deleteProvider: (id: string) =>
    request<{ deleted: boolean }>(`/api/settings/providers/${encodeURIComponent(id)}`, {
      method: 'DELETE',
    }),
  probeProvider: (id: string) =>
    request<{ ok: boolean; latency_ms: number; message: string; models: string[] }>(
      `/api/settings/providers/${encodeURIComponent(id)}/probe`,
      { method: 'POST' },
    ),
  fetchProviderModels: (input: {
    id?: string;
    kind: ProviderKind;
    base_url: string;
    api_key?: string;
  }) =>
    request<{ ok: boolean; latency_ms: number; message: string; models: string[] }>(
      '/api/settings/providers/models',
      {
        method: 'POST',
        body: JSON.stringify(input),
      },
    ),

  putRoots: (roots: string[]) =>
    request<{ roots: string[] }>('/api/settings/roots', {
      method: 'PUT',
      body: JSON.stringify({ roots }),
    }),
  putTheme: (theme: 'midnight' | 'daylight') =>
    request<{ theme: 'midnight' | 'daylight' }>('/api/settings/theme', {
      method: 'PUT',
      body: JSON.stringify({ theme }),
    }),

  createBot: (
    input: Partial<BotProfile> & {
      name: string;
      soul_md?: string;
      join_room_ids?: string[];
      onboarding?: boolean;
    },
  ) =>
    request<{ bot: BotProfile; main_thread: Thread; joined_rooms?: string[]; undo_id?: string }>(
      '/api/bots',
      {
        method: 'POST',
        body: JSON.stringify(input),
      },
    ),
  patchBot: (botId: string, patch: Record<string, any>) =>
    request<BotProfile>(`/api/bots/${encodeURIComponent(botId)}`, {
      method: 'PATCH',
      body: JSON.stringify(patch),
    }),
  deleteBot: (botId: string) =>
    request<{ deleted: boolean }>(`/api/bots/${encodeURIComponent(botId)}`, { method: 'DELETE' }),
  duplicateBot: (botId: string) =>
    request<{ bot: BotProfile; main_thread: Thread; undo_id?: string }>(
      `/api/bots/${encodeURIComponent(botId)}/duplicate`,
      { method: 'POST' },
    ),

  createRoom: (input: {
    name: string;
    description?: string;
    group_name?: string;
    lead_bot_id: string;
    routing_mode: RoutingMode;
    member_bot_ids: string[];
  }) =>
    request<{ room: Room; thread: Thread }>('/api/rooms', {
      method: 'POST',
      body: JSON.stringify(input),
    }),
  patchRoom: (roomId: string, patch: Record<string, any>) =>
    request<Room>(`/api/rooms/${encodeURIComponent(roomId)}`, {
      method: 'PATCH',
      body: JSON.stringify(patch),
    }),
  deleteRoom: (roomId: string) =>
    request<{ deleted: boolean }>(`/api/rooms/${encodeURIComponent(roomId)}`, { method: 'DELETE' }),

  exportTeamPackage: (input: {
    bot_ids?: string[];
    room_ids?: string[];
    include_routines?: boolean;
  }) =>
    request<import('../types').TeamExportResponse>('/api/teams/export', {
      method: 'POST',
      body: JSON.stringify(input),
    }),
  previewTeamImport: (markdown: string) =>
    request<import('../types').TeamImportPreview>('/api/teams/import/preview', {
      method: 'POST',
      body: JSON.stringify({ markdown }),
    }),
  applyTeamImport: (input: {
    markdown: string;
    import_rooms?: boolean;
    import_routines?: boolean;
  }) =>
    request<import('../types').TeamImportApplyResult>('/api/teams/import', {
      method: 'POST',
      body: JSON.stringify(input),
    }),

  listGroups: () => request<import('../types').BotGroup[]>('/api/groups'),
  createGroup: (name: string, color?: string) =>
    request<{ groups: import('../types').BotGroup[] }>('/api/groups', {
      method: 'POST',
      body: JSON.stringify({ name, color }),
    }),
  updateGroup: (oldName: string, patch: { name?: string; color?: string | null }) =>
    request<{ groups: import('../types').BotGroup[] }>(
      `/api/groups/${encodeURIComponent(oldName)}`,
      {
        method: 'PATCH',
        body: JSON.stringify(patch),
      },
    ),
  deleteGroup: (name: string) =>
    request<{ groups: import('../types').BotGroup[] }>(
      `/api/groups/${encodeURIComponent(name)}`,
      { method: 'DELETE' },
    ),
  reorderGroups: (order: string[]) =>
    request<{ groups: import('../types').BotGroup[] }>('/api/groups/order', {
      method: 'PUT',
      body: JSON.stringify({ order }),
    }),

  listBotThreads: (
    botId: string,
    opts?: { page?: number; pageSize?: number; q?: string; includeArchived?: boolean },
  ) => {
    const qs = new URLSearchParams();
    if (opts?.page != null) qs.set('page', String(opts.page));
    if (opts?.pageSize != null) qs.set('page_size', String(opts.pageSize));
    if (opts?.q && opts.q.trim()) qs.set('q', opts.q.trim());
    if (opts?.includeArchived) qs.set('include_archived', 'true');
    const suffix = qs.toString() ? `?${qs.toString()}` : '';
    return request<ThreadPageResponse>(
      `/api/bots/${encodeURIComponent(botId)}/threads${suffix}`,
    );
  },
  createThread: (botId: string, title?: string) =>
    request<Thread>(`/api/bots/${encodeURIComponent(botId)}/threads`, {
      method: 'POST',
      body: JSON.stringify({ title }),
    }),
  patchThread: (threadId: string, patch: Record<string, any>) =>
    request<Thread>(`/api/threads/${encodeURIComponent(threadId)}`, {
      method: 'PATCH',
      body: JSON.stringify(patch),
    }),
  deleteThread: (threadId: string) =>
    request<{ deleted: boolean }>(`/api/threads/${encodeURIComponent(threadId)}`, {
      method: 'DELETE',
    }),
  listMessages: (
    threadId: string,
    opts?: { limit?: number; before?: string | null; visibleOnly?: boolean; signal?: AbortSignal },
  ) => {
    const qs = new URLSearchParams();
    if (opts?.limit != null) qs.set('limit', String(opts.limit));
    if (opts?.before) qs.set('before', opts.before);
    if (opts?.visibleOnly !== false) qs.set('visible_only', 'true');
    const suffix = qs.toString() ? `?${qs.toString()}` : '';
    return request<MessagePageResponse>(
      `/api/threads/${encodeURIComponent(threadId)}/messages${suffix}`,
      opts?.signal ? { signal: opts.signal } : undefined,
    );
  },
  getThreadContext: (threadId: string) =>
    request<ThreadContextStats>(`/api/threads/${encodeURIComponent(threadId)}/context`),
  resetThreadContext: (threadId: string) =>
    request<{ thread: Thread; message: MessageRecord; context: ThreadContextStats }>(
      `/api/threads/${encodeURIComponent(threadId)}/context/reset`,
      { method: 'POST', body: JSON.stringify({}) },
    ),
  restoreThreadContext: (threadId: string) =>
    request<{ thread: Thread; context: ThreadContextStats }>(
      `/api/threads/${encodeURIComponent(threadId)}/context/restore`,
      { method: 'POST', body: JSON.stringify({}) },
    ),
  globalSearch: (q: string, limit = 20) =>
    request<GlobalSearchResult>(
      `/api/search?q=${encodeURIComponent(q)}&limit=${encodeURIComponent(String(limit))}`,
    ),
  uploadAttachment: async (
    file: File,
    opts?: { filename?: string; signal?: AbortSignal },
  ): Promise<ImageAttachment> => {
    const qs = new URLSearchParams();
    const effectiveName = opts?.filename || file.name;
    if (effectiveName) qs.set('filename', effectiveName);
    const resp = await fetch(`/api/uploads/file?${qs.toString()}`, {
      method: 'POST',
      credentials: 'include',
      signal: opts?.signal,
      headers: {
        'Content-Type': file.type || 'application/octet-stream',
      },
      body: file,
    });
    const text = await resp.text();
    let data: any = null;
    try {
      data = text ? JSON.parse(text) : null;
    } catch {
      data = null;
    }
    if (!resp.ok) {
      if (resp.status === 401 && unauthorizedHandler) {
        unauthorizedHandler();
      }
      throw new ApiError(resp.status, data?.error || `附件上传失败 (HTTP ${resp.status})`, data);
    }
    return data as ImageAttachment;
  },
  uploadImage: async (file: File): Promise<ImageAttachment> => {
    const qs = new URLSearchParams();
    if (file.name) qs.set('filename', file.name);
    const resp = await fetch(`/api/uploads/image?${qs.toString()}`, {
      method: 'POST',
      credentials: 'include',
      headers: {
        'Content-Type': file.type || 'application/octet-stream',
      },
      body: file,
    });
    const text = await resp.text();
    let data: any = null;
    try {
      data = text ? JSON.parse(text) : null;
    } catch {
      data = null;
    }
    if (!resp.ok) {
      if (resp.status === 401 && unauthorizedHandler) {
        unauthorizedHandler();
      }
      throw new ApiError(resp.status, data?.error || `图片上传失败 (HTTP ${resp.status})`, data);
    }
    return data as ImageAttachment;
  },
  submitTurn: (
    threadId: string,
    content: string,
    sendId = newSendId(),
    attachments: ImageAttachment[] = [],
  ) =>
    request<any>(`/api/threads/${encodeURIComponent(threadId)}/turns`, {
      method: 'POST',
      body: JSON.stringify({ content, sendId, attachments }),
    }),
  interruptTurn: (threadId: string) =>
    request<{ interrupted: boolean }>(`/api/threads/${encodeURIComponent(threadId)}/interrupt`, {
      method: 'POST',
    }),

  getBotMemory: (botId: string, path = 'MEMORY.md') =>
    request<MemoryFileView>(
      `/api/bots/${encodeURIComponent(botId)}/memory/file?path=${encodeURIComponent(path)}`,
    ),
  putBotMemory: (botId: string, path: string, content: string, expectedHash?: string) =>
    request<MemoryFileView>(
      `/api/bots/${encodeURIComponent(botId)}/memory/file?path=${encodeURIComponent(path)}`,
      {
        method: 'PUT',
        body: JSON.stringify({ content, expectedHash }),
      },
    ),
  deleteBotMemory: (botId: string, path: string) =>
    request<{ deleted: boolean; path: string }>(
      `/api/bots/${encodeURIComponent(botId)}/memory/file?path=${encodeURIComponent(path)}`,
      { method: 'DELETE' },
    ),
  listBotTopics: (botId: string) =>
    request<{ topics: import('../types').TopicSummary[] }>(
      `/api/bots/${encodeURIComponent(botId)}/memory/topics`,
    ),
  tidyBotMemory: (botId: string) =>
    request<any>(`/api/bots/${encodeURIComponent(botId)}/memory/tidy`, { method: 'POST' }),
  getBotJournal: (botId: string) =>
    request<{ entries: JournalEntry[] }>(`/api/bots/${encodeURIComponent(botId)}/memory/journal`),
  revertBotJournal: (botId: string, entry_id: string) =>
    request<MemoryFileView>(`/api/bots/${encodeURIComponent(botId)}/memory/journal/revert`, {
      method: 'POST',
      body: JSON.stringify({ entry_id }),
    }),
  getSharedMemory: (name: string) =>
    request<MemoryFileView>(`/api/shared-memory/${encodeURIComponent(name)}`),
  putSharedMemory: (name: string, content: string, expectedHash?: string) =>
    request<MemoryFileView>(`/api/shared-memory/${encodeURIComponent(name)}`, {
      method: 'PUT',
      body: JSON.stringify({ content, expectedHash }),
    }),
  getSharedJournal: () =>
    request<{ entries: JournalEntry[] }>('/api/shared-memory/journal'),
  revertSharedJournal: (entry_id: string) =>
    request<MemoryFileView>('/api/shared-memory/journal/revert', {
      method: 'POST',
      body: JSON.stringify({ entry_id }),
    }),
  getMemoryBlocklist: () =>
    request<{ terms: string[] }>('/api/shared-memory/blocklist'),
  removeMemoryBlocklistTerm: (term: string) =>
    request<{ removed: boolean; terms: string[] }>('/api/shared-memory/blocklist', {
      method: 'DELETE',
      body: JSON.stringify({ term }),
    }),

  listAssignments: (limit = 80) =>
    request<{ assignments: import('../types').Assignment[] }>(`/api/assignments?limit=${limit}`),

  respondRequest: (
    reqId: string,
    payload: { decision: string; selected?: string[]; free_text?: string },
  ) =>
    request<{ ok: boolean; approved: boolean; decision: string }>(
      `/api/requests/${encodeURIComponent(reqId)}/respond`,
      {
        method: 'POST',
        body: JSON.stringify(payload),
      },
    ),

  listUndo: () => request<{ entries: UndoEntry[] }>('/api/undo'),
  revertUndo: (undoId: string) =>
    request<UndoEntry>(`/api/undo/${encodeURIComponent(undoId)}/revert`, { method: 'POST' }),

  health: () => request<{ ok: boolean; service: string; version: string }>('/health'),
  getUpdateStatus: () => request<UpdateStatus>('/api/update/status'),
  putUpdateConfig: (input: UpdateConfigInput) =>
    request<UpdateStatus>('/api/update/config', {
      method: 'PUT',
      body: JSON.stringify(input),
    }),
  checkUpdate: () => request<UpdateStatus>('/api/update/check', { method: 'POST' }),
  installUpdate: (force = false, background = true) =>
    request<UpdateStatus>('/api/update/install', {
      method: 'POST',
      body: JSON.stringify({ force, background }),
    }),
  cancelUpdate: () =>
    request<UpdateStatus>('/api/update/cancel', {
      method: 'POST',
    }),
  uploadUpdatePackage: (
    file: File,
    expectedSha256?: string,
    onProgress?: (pct: number) => void,
  ) =>
    new Promise<UpdateStatus>((resolve, reject) => {
      const qs = new URLSearchParams();
      qs.set('filename', file.name);
      if (expectedSha256 && expectedSha256.trim()) {
        qs.set('sha256', expectedSha256.trim());
      }
      const xhr = new XMLHttpRequest();
      xhr.open('POST', `/api/update/upload?${qs.toString()}`);
      xhr.withCredentials = true;
      xhr.setRequestHeader('Content-Type', 'application/octet-stream');

      xhr.upload.onprogress = (ev) => {
        if (ev.lengthComputable && ev.total > 0 && onProgress) {
          onProgress(Math.min(100, Math.round((ev.loaded / ev.total) * 100)));
        }
      };

      xhr.onload = () => {
        let parsed: any = null;
        try {
          parsed = xhr.responseText ? JSON.parse(xhr.responseText) : null;
        } catch {
          parsed = null;
        }
        if (xhr.status === 401) {
          unauthorizedHandler?.();
        }
        if (xhr.status >= 200 && xhr.status < 300) {
          resolve(parsed as UpdateStatus);
        } else {
          reject(
            new ApiError(
              xhr.status,
              parsed?.error || `上传失败（HTTP ${xhr.status}）`,
              parsed,
            ),
          );
        }
      };

      xhr.onerror = () => {
        reject(new Error('网络连接中断，安装包上传失败'));
      };

      xhr.send(file);
    }),

  // --- App Center ---
  getAppCenter: () => request<AppCenterOverview>('/api/app-center'),
  installBotTemplate: (
    templateId: string,
    input?: { name?: string; group_name?: string; join_room_ids?: string[] },
  ) =>
    request<{
      bot: BotProfile;
      main_thread: Thread;
      joined_rooms?: string[];
      undo_id?: string;
      template_id: string;
    }>(`/api/app-center/templates/${encodeURIComponent(templateId)}/install`, {
      method: 'POST',
      body: JSON.stringify(input || {}),
    }),
  patchBuiltinMcpBots: (serviceId: string, bot_ids: string[]) =>
    request<AppCenterOverview>(
      `/api/app-center/builtin-mcp/${encodeURIComponent(serviceId)}/bots`,
      {
        method: 'PATCH',
        body: JSON.stringify({ bot_ids }),
      },
    ),
  upsertMcpServer: (input: {
    id?: string;
    name: string;
    description?: string;
    endpoint_url: string;
    auth_token?: string;
    headers?: Record<string, string>;
    enabled?: boolean;
    allowed_bot_ids?: string[];
  }) =>
    request<McpServerRecord>('/api/app-center/mcp', {
      method: 'PUT',
      body: JSON.stringify(input),
    }),
  deleteMcpServer: (id: string) =>
    request<{ deleted: boolean }>(`/api/app-center/mcp/${encodeURIComponent(id)}`, {
      method: 'DELETE',
    }),
  syncMcpServer: (id: string) =>
    request<McpServerRecord>(`/api/app-center/mcp/${encodeURIComponent(id)}/sync`, {
      method: 'POST',
    }),
  patchMcpServerBots: (id: string, bot_ids: string[]) =>
    request<McpServerRecord>(`/api/app-center/mcp/${encodeURIComponent(id)}/bots`, {
      method: 'PATCH',
      body: JSON.stringify({ bot_ids }),
    }),
  putMediaHubConfig: (input: {
    base_url?: string;
    access_token?: string;
    username?: string;
    password?: string;
    auto_grant_primary?: boolean;
  }) =>
    request<{ overview: AppCenterOverview; probe_error?: string | null }>(
      '/api/app-center/media-hub/config',
      {
        method: 'PUT',
        body: JSON.stringify(input),
      },
    ),
  testMediaHub: () =>
    request<{ overview: AppCenterOverview; probe_error?: string | null }>(
      '/api/app-center/media-hub/test',
      {
        method: 'POST',
      },
    ),
  deleteMediaHubConfig: () =>
    request<AppCenterOverview>('/api/app-center/media-hub/config', {
      method: 'DELETE',
    }),
  putTransmissionConfig: (input: {
    base_url?: string;
    rpc_path?: string;
    username?: string;
    password?: string;
    clear_password?: boolean;
    auto_grant_primary?: boolean;
  }) =>
    request<{ overview: AppCenterOverview; probe_error?: string | null }>(
      '/api/app-center/transmission/config',
      {
        method: 'PUT',
        body: JSON.stringify(input),
      },
    ),
  testTransmission: () =>
    request<{ overview: AppCenterOverview; probe_error?: string | null }>(
      '/api/app-center/transmission/test',
      {
        method: 'POST',
      },
    ),
  deleteTransmissionConfig: () =>
    request<AppCenterOverview>('/api/app-center/transmission/config', {
      method: 'DELETE',
    }),
  upsertPtSite: (input: {
    id: string;
    name?: string;
    profile: string;
    origin: string;
    cookie?: string;
    expected_account_id?: string;
    user_agent?: string;
    proxy_url?: string;
    proxy_node_id?: string;
    enabled?: boolean;
    allow_export?: boolean;
    auto_grant_primary?: boolean;
  }) =>
    request<{ overview: AppCenterOverview; probe_error?: string | null }>(
      '/api/app-center/pt-sites/sites',
      {
        method: 'PUT',
        body: JSON.stringify(input),
      },
    ),
  testPtSite: (siteId: string) =>
    request<{ overview: AppCenterOverview; probe_error?: string | null }>(
      `/api/app-center/pt-sites/sites/${encodeURIComponent(siteId)}/test`,
      {
        method: 'POST',
      },
    ),
  deletePtSite: (siteId: string) =>
    request<AppCenterOverview>(
      `/api/app-center/pt-sites/sites/${encodeURIComponent(siteId)}`,
      {
        method: 'DELETE',
      },
    ),
  putPtSubscription: (input: { subscription_url: string; test_latency?: boolean }) =>
    request<{ overview: AppCenterOverview; sync_error?: string | null }>(
      '/api/app-center/pt-sites/subscription',
      {
        method: 'PUT',
        body: JSON.stringify(input),
      },
    ),
  syncPtSubscription: () =>
    request<{ overview: AppCenterOverview; sync_error?: string | null }>(
      '/api/app-center/pt-sites/subscription/sync',
      {
        method: 'POST',
        body: JSON.stringify({}),
      },
    ),
  testPtSubscription: () =>
    request<{ overview: AppCenterOverview; reachable: number; total: number }>(
      '/api/app-center/pt-sites/subscription/test',
      {
        method: 'POST',
        body: JSON.stringify({}),
      },
    ),
  deletePtSubscription: () =>
    request<AppCenterOverview>('/api/app-center/pt-sites/subscription', {
      method: 'DELETE',
    }),
  putComposioConfig: (input: {
    api_key?: string;
    base_url?: string;
    entity_id?: string;
    clear_api_key?: boolean;
  }) =>
    request<{ overview: AppCenterOverview; sync_error?: string | null }>(
      '/api/app-center/composio/config',
      {
        method: 'PUT',
        body: JSON.stringify(input),
      },
    ),
  syncComposio: () =>
    request<AppCenterOverview>('/api/app-center/composio/sync', { method: 'POST' }),
  connectComposioApp: (toolkitSlug: string, callback_url?: string) =>
    request<{
      toolkit_slug: string;
      redirect_url: string;
      connected_account_id?: string | null;
    }>(`/api/app-center/composio/connect/${encodeURIComponent(toolkitSlug)}`, {
      method: 'POST',
      body: JSON.stringify(callback_url ? { callback_url } : {}),
    }),
  disconnectComposioApp: (toolkitSlug: string) =>
    request<AppCenterOverview>(
      `/api/app-center/composio/accounts/${encodeURIComponent(toolkitSlug)}`,
      { method: 'DELETE' },
    ),
  patchComposioAppBots: (toolkitSlug: string, bot_ids: string[]) =>
    request<ComposioAppRecord>(
      `/api/app-center/composio/apps/${encodeURIComponent(toolkitSlug)}/bots`,
      {
        method: 'PATCH',
        body: JSON.stringify({ bot_ids }),
      },
    ),

  // Lightweight Agent Scheduled Tasks (Routines)
  listRoutines: () =>
    request<{ routines: RoutineRecord[]; runs: RoutineRunRecord[]; server_timezone: string }>(
      '/api/routines',
    ),
  createRoutine: (input: {
    name: string;
    bot_id: string;
    thread_id?: string | null;
    delivery_mode?: RoutineDeliveryMode;
    schedule: RoutineSchedule;
    prompt: string;
    enabled?: boolean;
    continuity?: boolean;
  }) =>
    request<RoutineMutationOutcome>('/api/routines', {
      method: 'POST',
      body: JSON.stringify(input),
    }),
  previewRoutineSchedule: (schedule: RoutineSchedule, count = 3) =>
    request<RoutinePreview>('/api/routines/preview', {
      method: 'POST',
      body: JSON.stringify({ schedule, count }),
    }),
  patchRoutine: (
    id: string,
    patch: {
      name?: string;
      bot_id?: string;
      thread_id?: string | null;
      delivery_mode?: RoutineDeliveryMode;
      schedule?: RoutineSchedule;
      prompt?: string;
      enabled?: boolean;
      continuity?: boolean;
    },
  ) =>
    request<RoutineMutationOutcome>(`/api/routines/${encodeURIComponent(id)}`, {
      method: 'PATCH',
      body: JSON.stringify(patch),
    }),
  deleteRoutine: (id: string) =>
    request<{ deleted: boolean; id: string; undo_id: string }>(
      `/api/routines/${encodeURIComponent(id)}`,
      { method: 'DELETE' },
    ),
  runRoutineNow: (id: string) =>
    request<{ run: RoutineRunRecord }>(`/api/routines/${encodeURIComponent(id)}/run-now`, {
      method: 'POST',
      body: JSON.stringify({}),
    }),
  listRoutineRuns: (id: string, limit = 20) =>
    request<{ runs: RoutineRunRecord[] }>(
      `/api/routines/${encodeURIComponent(id)}/runs?limit=${limit}`,
    ),

  // Per-bot adaptive quick tags
  refreshBotQuickTags: (botId: string) =>
    request<{ bot_id: string; tags: QuickTag[]; updated_at: string }>(
      `/api/bots/${encodeURIComponent(botId)}/quick-tags/refresh`,
      { method: 'POST', body: JSON.stringify({}) },
    ),

  // Composio dynamic toolkit catalog search
  searchComposioToolkits: (params: {
    search?: string;
    category?: string;
    limit?: number;
    cursor?: string;
  }) => {
    const qs = new URLSearchParams();
    if (params.search?.trim()) qs.set('search', params.search.trim());
    if (params.category?.trim()) qs.set('category', params.category.trim());
    if (params.limit) qs.set('limit', String(params.limit));
    if (params.cursor?.trim()) qs.set('cursor', params.cursor.trim());
    const qStr = qs.toString();
    return request<ComposioToolkitSearchResult>(
      `/api/app-center/composio/toolkits${qStr ? `?${qStr}` : ''}`,
    );
  },

  // Native Telegram Messaging Channel
  getTelegramChannel: () => request<TelegramChannelView>('/api/messaging/telegram'),
  configureTelegramChannel: (input: {
    bot_token: string;
    proxy_url?: string;
    default_bot_id?: string;
  }) =>
    request<TelegramChannelView>('/api/messaging/telegram/configure', {
      method: 'POST',
      body: JSON.stringify(input),
    }),
  regenerateTelegramCode: () =>
    request<TelegramChannelView>('/api/messaging/telegram/regenerate-code', {
      method: 'POST',
      body: JSON.stringify({}),
    }),
  patchTelegramChannel: (patch: {
    enabled?: boolean;
    default_bot_id?: string;
    proxy_url?: string | null;
  }) =>
    request<TelegramChannelView>('/api/messaging/telegram', {
      method: 'PATCH',
      body: JSON.stringify(patch),
    }),
  testTelegramChannel: () =>
    request<TelegramChannelView>('/api/messaging/telegram/test', {
      method: 'POST',
      body: JSON.stringify({}),
    }),
  disconnectTelegramChannel: () =>
    request<TelegramChannelView>('/api/messaging/telegram', { method: 'DELETE' }),

  // Token Usage Statistics & Spend-Guard Budget
  getUsageSummary: (days = 30) =>
    request<UsageSummary>(`/api/usage/summary?days=${encodeURIComponent(String(days))}`),
  getUsageBudget: () =>
    request<{ budget: UsageBudgetConfig; status: UsageBudgetStatus }>('/api/usage/budget'),
  putUsageBudget: (budget: UsageBudgetConfig) =>
    request<{ budget: UsageBudgetConfig; status: UsageBudgetStatus }>('/api/usage/budget', {
      method: 'PUT',
      body: JSON.stringify(budget),
    }),
  clearUsageHistory: () =>
    request<{ ok: boolean; deleted: number }>('/api/usage/history', { method: 'DELETE' }),
  getUsageExportUrl: (days = 30) =>
    `/api/usage/export.csv?days=${encodeURIComponent(String(days))}`,
};
