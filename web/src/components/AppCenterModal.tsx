import { useEffect, useMemo, useRef, useState } from 'preact/hooks';
import { api } from '../api/client';
import {
  appCenterTab,
  bots,
  loadBootstrap,
  mobileLeftOpen,
  openSettings,
  selectThread,
  showAppCenter,
  showToast,
} from '../state/store';
import type {
  AppCenterOverview,
  BotProfile,
  BotTemplate,
  BuiltinMcpService,
  ComposioAppRecord,
  ComposioToolkitCatalogItem,
  McpServerRecord,
} from '../types';
import {
  ComposioAppIcon,
  McpServiceBadgeIcon,
  TemplateBadgeIcon,
  UiIcon,
} from './AppIcons';
import { BotAvatar } from './BotAvatar';

function BotAccessEditor({
  allBots,
  selectedIds,
  busy,
  onSave,
  onCancel,
}: {
  allBots: BotProfile[];
  selectedIds: string[];
  busy: boolean;
  onSave: (nextIds: string[]) => void;
  onCancel: () => void;
}) {
  const [draft, setDraft] = useState<string[]>(selectedIds);

  function toggle(id: string) {
    setDraft((prev) => (prev.includes(id) ? prev.filter((x) => x !== id) : [...prev, id]));
  }

  return (
    <div
      class="mt-2.5 p-2.5 rounded-xl border space-y-2"
      style={{ background: 'var(--bg-app)', borderColor: 'var(--border-strong)' }}
    >
      <div class="flex items-center justify-between text-[11px]">
        <span class="font-medium" style={{ color: 'var(--text-primary)' }}>
          选择允许使用此服务的机器人
        </span>
        <div class="flex items-center gap-2">
          <button
            type="button"
            onClick={() => setDraft(allBots.map((b) => b.id))}
            class="underline cursor-pointer"
            style={{ color: 'var(--text-secondary)' }}
          >
            全选
          </button>
          <button
            type="button"
            onClick={() => setDraft([])}
            class="underline cursor-pointer"
            style={{ color: 'var(--text-secondary)' }}
          >
            清空
          </button>
        </div>
      </div>
      <div class="flex flex-wrap gap-1.5">
        {allBots.map((b) => {
          const active = draft.includes(b.id);
          return (
            <button
              key={b.id}
              type="button"
              onClick={() => toggle(b.id)}
              class="inline-flex items-center gap-1.5 px-2 py-1 rounded-lg border text-[11px] cursor-pointer transition"
              style={{
                background: active ? 'var(--accent-soft)' : 'var(--bg-card)',
                borderColor: active ? 'var(--accent)' : 'var(--border-subtle)',
                color: active ? 'var(--accent)' : 'var(--text-secondary)',
              }}
            >
              <BotAvatar color={b.color} size="xs" isChief={b.id === 'xiaozhi'} />
              <span class="truncate max-w-[110px]">{b.name}</span>
              {active && <UiIcon name="check" size={11} />}
            </button>
          );
        })}
      </div>
      <div class="flex items-center justify-end gap-1.5 pt-1">
        <button
          type="button"
          onClick={onCancel}
          class="px-2.5 py-1 rounded-lg border text-[11px] cursor-pointer"
          style={{ borderColor: 'var(--border-subtle)', color: 'var(--text-secondary)' }}
        >
          取消
        </button>
        <button
          type="button"
          disabled={busy}
          onClick={() => onSave(draft)}
          class="px-2.5 py-1 rounded-lg text-[11px] font-medium cursor-pointer disabled:opacity-50"
          style={{ background: 'var(--accent)', color: '#fff' }}
        >
          {busy ? '保存中...' : '保存权限'}
        </button>
      </div>
    </div>
  );
}

export function AppCenterModal() {
  const open = showAppCenter.value;
  const tab = appCenterTab.value;

  const [overview, setOverview] = useState<AppCenterOverview | null>(null);
  const [loading, setLoading] = useState(false);
  const [search, setSearch] = useState('');
  const [tplCategory, setTplCategory] = useState<string>('全部');
  const [composioCategory, setComposioCategory] = useState<string>('全部');

  // Expanded panels / editors
  const [expandedServiceId, setExpandedServiceId] = useState<string | null>(null);
  const [editingAccessKey, setEditingAccessKey] = useState<string | null>(null);
  const [previewTplId, setPreviewTplId] = useState<string | null>(null);
  const [busyKey, setBusyKey] = useState<string | null>(null);

  // Add / edit custom MCP server form
  const [showMcpForm, setShowMcpForm] = useState(false);
  const [mcpEditId, setMcpEditId] = useState<string | null>(null);
  const [mcpName, setMcpName] = useState('');
  const [mcpUrl, setMcpUrl] = useState('');
  const [mcpDesc, setMcpDesc] = useState('');
  const [mcpToken, setMcpToken] = useState('');
  const [mcpAllowedBots, setMcpAllowedBots] = useState<string[]>([]);

  // Composio key setup form
  const [showComposioKeyForm, setShowComposioKeyForm] = useState(false);
  const [compApiKey, setCompApiKey] = useState('');
  const [compEntityId, setCompEntityId] = useState('qnap-owner');
  const [compBaseUrl, setCompBaseUrl] = useState('https://backend.composio.dev/api/v3');
  const compKeyInputRef = useRef<HTMLInputElement>(null);

  // Composio official toolkit directory live search
  const [dirQuery, setDirQuery] = useState('');
  const [dirItems, setDirItems] = useState<ComposioToolkitCatalogItem[]>([]);
  const [dirCursor, setDirCursor] = useState<string | null>(null);
  const [dirLoading, setDirLoading] = useState(false);
  const [dirLoaded, setDirLoaded] = useState(false);

  // QnapMediaHub plugin MCP connection form
  const [showMediaHubForm, setShowMediaHubForm] = useState(false);
  const [mhBaseUrl, setMhBaseUrl] = useState('http://127.0.0.1:8620');
  const [mhAuthMode, setMhAuthMode] = useState<'password' | 'token'>('password');
  const [mhUsername, setMhUsername] = useState('');
  const [mhPassword, setMhPassword] = useState('');
  const [mhToken, setMhToken] = useState('');

  // Transmission PT download MCP connection form
  const [showTransmissionForm, setShowTransmissionForm] = useState(false);
  const [trBaseUrl, setTrBaseUrl] = useState('http://127.0.0.1:9091');
  const [trRpcPath, setTrRpcPath] = useState('/transmission/rpc');
  const [trUsername, setTrUsername] = useState('');
  const [trPassword, setTrPassword] = useState('');

  // PT Sites scraping MCP management form
  const [showPtSiteForm, setShowPtSiteForm] = useState(false);
  const [ptEditingId, setPtEditingId] = useState<string | null>(null);
  const [ptSiteId, setPtSiteId] = useState('');
  const [ptSiteName, setPtSiteName] = useState('');
  const [ptProfile, setPtProfile] = useState('pthome');
  const [ptOrigin, setPtOrigin] = useState('');
  const [ptCookie, setPtCookie] = useState('');
  const [ptExpectedUid, setPtExpectedUid] = useState('');
  const [ptProxyMode, setPtProxyMode] = useState<'direct' | 'node' | 'custom'>('direct');
  const [ptProxyNodeId, setPtProxyNodeId] = useState('');
  const [ptProxyUrl, setPtProxyUrl] = useState('');
  const [ptAllowExport, setPtAllowExport] = useState(true);
  const [ptEnabled, setPtEnabled] = useState(true);

  // Clash subscription proxy pool panel for PT sites
  const [showPtSubPanel, setShowPtSubPanel] = useState(false);
  const [ptSubUrl, setPtSubUrl] = useState('');

  const visibleBots = useMemo(() => bots.value.filter((b) => !b.hidden), [bots.value]);
  const botMap = useMemo(() => {
    const m = new Map<string, BotProfile>();
    for (const b of visibleBots) m.set(b.id, b);
    return m;
  }, [visibleBots]);

  async function refreshOverview(silent = false) {
    if (!silent) setLoading(true);
    try {
      const data = await api.getAppCenter();
      setOverview(data);
      setCompEntityId(data.composio_config.entity_id || 'qnap-owner');
      setCompBaseUrl(data.composio_config.base_url || 'https://backend.composio.dev/api/v3');
      setMhBaseUrl(data.media_hub_config?.base_url || 'http://127.0.0.1:8620');
      if (data.media_hub_config?.username) {
        setMhUsername(data.media_hub_config.username);
      }
      setTrBaseUrl(data.transmission_config?.base_url || 'http://127.0.0.1:9091');
      setTrRpcPath(data.transmission_config?.rpc_path || '/transmission/rpc');
      setTrUsername(data.transmission_config?.username || '');
    } catch (err: any) {
      showToast(err?.message || '加载应用中心失败', 'error');
    } finally {
      if (!silent) setLoading(false);
    }
  }

  useEffect(() => {
    if (!open) return;
    void refreshOverview();
    function onKeyDown(e: KeyboardEvent) {
      if (e.key === 'Escape') showAppCenter.value = false;
    }
    document.addEventListener('keydown', onKeyDown);
    return () => document.removeEventListener('keydown', onKeyDown);
  }, [open]);

  if (!open) return null;

  const q = search.trim().toLowerCase();

  const templates = overview?.templates || [];
  const builtinServices = overview?.builtin_mcp_services || [];
  const customMcpServers = overview?.mcp_servers || [];
  const mediaHubConfig = overview?.media_hub_config;
  const transmissionConfig = overview?.transmission_config;
  const ptSitesConfig = overview?.pt_sites_config;
  const composioConfig = overview?.composio_config;
  const composioApps = overview?.composio_apps || [];

  const templateCategories = ['全部', ...Array.from(new Set(templates.map((t) => t.category)))];
  const composioCategories = ['全部', ...Array.from(new Set(composioApps.map((a) => a.category)))];

  const filteredTemplates = templates.filter((t) => {
    if (tplCategory !== '全部' && t.category !== tplCategory) return false;
    if (!q) return true;
    return (
      t.name.toLowerCase().includes(q) ||
      t.tagline.toLowerCase().includes(q) ||
      t.category.toLowerCase().includes(q) ||
      t.tags.some((tag) => tag.toLowerCase().includes(q))
    );
  });

  const filteredBuiltinMcp = builtinServices.filter((s) => {
    if (!q) return true;
    return (
      s.name.toLowerCase().includes(q) ||
      s.description.toLowerCase().includes(q) ||
      s.tools.some((t) => t.name.toLowerCase().includes(q) || t.description.toLowerCase().includes(q))
    );
  });

  const filteredCustomMcp = customMcpServers.filter((s) => {
    if (!q) return true;
    return (
      s.name.toLowerCase().includes(q) ||
      s.description.toLowerCase().includes(q) ||
      s.endpoint_url.toLowerCase().includes(q) ||
      s.tools.some((t) => t.name.toLowerCase().includes(q))
    );
  });

  const filteredComposio = composioApps.filter((a) => {
    if (composioCategory !== '全部' && a.category !== composioCategory) return false;
    if (!q) return true;
    return (
      a.display_name.toLowerCase().includes(q) ||
      a.toolkit_slug.toLowerCase().includes(q) ||
      a.description.toLowerCase().includes(q) ||
      a.category.toLowerCase().includes(q)
    );
  });

  const connectedComposio = filteredComposio.filter((a) => a.connected);
  const availableComposio = filteredComposio.filter((a) => !a.connected);

  const readyBuiltinCount = builtinServices.filter((s) =>
    s.id === 'builtin-qnap-media-hub' ? mediaHubConfig?.status === 'connected' : true,
  ).length;
  const totalConnectedCount =
    readyBuiltinCount +
    customMcpServers.filter((s) => s.enabled && s.status === 'connected').length +
    composioApps.filter((a) => a.connected).length;

  function renderBotNamesSummary(ids: string[]) {
    const matched = ids.map((id) => botMap.get(id)).filter(Boolean) as BotProfile[];
    if (matched.length === 0) return '暂未分配机器人';
    if (matched.length <= 3) return matched.map((b) => b.name).join('、');
    return `${matched
      .slice(0, 3)
      .map((b) => b.name)
      .join('、')} 等 ${matched.length} 个`;
  }

  function renderBotEmojiStack(ids: string[]) {
    const matched = ids.map((id) => botMap.get(id)).filter(Boolean) as BotProfile[];
    if (matched.length === 0) return null;
    return (
      <span class="inline-flex items-center -space-x-1.5 ml-1">
        {matched.slice(0, 4).map((b) => (
          <span
            key={b.id}
            class="inline-flex items-center justify-center rounded-full ring-1"
            style={{
              background: 'var(--bg-app)',
              '--tw-ring-color': 'var(--bg-card)',
            }}
            title={b.name}
          >
            <BotAvatar color={b.color} size="xs" isChief={b.id === 'xiaozhi'} />
          </span>
        ))}
      </span>
    );
  }

  // --- Handlers ---

  async function onInstallTemplate(tpl: BotTemplate) {
    setBusyKey(`tpl:${tpl.id}`);
    try {
      const res = await api.installBotTemplate(tpl.id);
      await loadBootstrap();
      showAppCenter.value = false;
      mobileLeftOpen.value = false;
      await selectThread(res.main_thread.id);
      showToast(`已引用模板创建机器人：${res.bot.name}`);
    } catch (err: any) {
      showToast(err?.message || '引用模板创建失败', 'error');
    } finally {
      setBusyKey(null);
    }
  }

  async function onSaveBuiltinBots(service: BuiltinMcpService, nextIds: string[]) {
    setBusyKey(`builtin:${service.id}`);
    try {
      const next = await api.patchBuiltinMcpBots(service.id, nextIds);
      setOverview(next);
      setEditingAccessKey(null);
      await loadBootstrap();
      showToast(`已更新「${service.name}」的机器人访问权限`);
    } catch (err: any) {
      showToast(err?.message || '更新权限失败', 'error');
    } finally {
      setBusyKey(null);
    }
  }

  function openNewMcpForm() {
    setMcpEditId(null);
    setMcpName('');
    setMcpUrl('');
    setMcpDesc('');
    setMcpToken('');
    setMcpAllowedBots(visibleBots.map((b) => b.id));
    setShowMcpForm(true);
    appCenterTab.value = 'mcp';
  }

  function openEditMcpForm(srv: McpServerRecord) {
    setMcpEditId(srv.id);
    setMcpName(srv.name);
    setMcpUrl(srv.endpoint_url);
    setMcpDesc(srv.description);
    setMcpToken('');
    setMcpAllowedBots(srv.allowed_bot_ids);
    setShowMcpForm(true);
  }

  async function onSubmitMcpServer(e: Event) {
    e.preventDefault();
    if (!mcpName.trim() || !mcpUrl.trim()) {
      showToast('请填写 MCP 服务器名称与端点地址', 'warn');
      return;
    }
    setBusyKey('mcp:save');
    try {
      const saved = await api.upsertMcpServer({
        id: mcpEditId || undefined,
        name: mcpName.trim(),
        description: mcpDesc.trim(),
        endpoint_url: mcpUrl.trim(),
        auth_token: mcpToken.trim() || undefined,
        enabled: true,
        allowed_bot_ids: mcpAllowedBots,
      });
      setShowMcpForm(false);
      await refreshOverview(true);
      if (saved.status === 'connected') {
        showToast(`MCP 服务器「${saved.name}」已连接，发现 ${saved.tools.length} 个工具`);
      } else {
        showToast(
          `已保存 MCP 服务器「${saved.name}」，但探测失败：${saved.last_error || '请检查地址'}`,
          'warn',
        );
      }
    } catch (err: any) {
      showToast(err?.message || '保存 MCP 服务器失败', 'error');
    } finally {
      setBusyKey(null);
    }
  }

  async function onSyncMcp(srv: McpServerRecord) {
    setBusyKey(`mcp:sync:${srv.id}`);
    try {
      const updated = await api.syncMcpServer(srv.id);
      await refreshOverview(true);
      if (updated.status === 'connected') {
        showToast(`「${updated.name}」同步成功，共 ${updated.tools.length} 个工具`);
      } else {
        showToast(`「${updated.name}」连接失败：${updated.last_error || '未知错误'}`, 'warn');
      }
    } catch (err: any) {
      showToast(err?.message || '同步 MCP 失败', 'error');
    } finally {
      setBusyKey(null);
    }
  }

  async function onDeleteMcp(srv: McpServerRecord) {
    setBusyKey(`mcp:del:${srv.id}`);
    try {
      await api.deleteMcpServer(srv.id);
      await refreshOverview(true);
      showToast(`已移除 MCP 服务器：${srv.name}`);
    } catch (err: any) {
      showToast(err?.message || '删除 MCP 失败', 'error');
    } finally {
      setBusyKey(null);
    }
  }

  async function onSaveMcpBots(srv: McpServerRecord, nextIds: string[]) {
    setBusyKey(`mcp:bots:${srv.id}`);
    try {
      await api.patchMcpServerBots(srv.id, nextIds);
      setEditingAccessKey(null);
      await refreshOverview(true);
      showToast(`已更新「${srv.name}」的机器人访问权限`);
    } catch (err: any) {
      showToast(err?.message || '更新权限失败', 'error');
    } finally {
      setBusyKey(null);
    }
  }

  async function onSaveMediaHubConfig(e: Event) {
    e.preventDefault();
    if (!mhBaseUrl.trim()) {
      showToast('请填写 QnapMediaHub 服务地址', 'warn');
      return;
    }
    if (mhAuthMode === 'password' && !mediaHubConfig?.configured && (!mhUsername.trim() || !mhPassword)) {
      showToast('请输入 QnapMediaHub 管理员用户名和密码', 'warn');
      return;
    }
    if (mhAuthMode === 'token' && !mediaHubConfig?.configured && !mhToken.trim()) {
      showToast('请输入 QnapMediaHub 访问令牌（Token）', 'warn');
      return;
    }

    setBusyKey('mediahub:save');
    try {
      const payload =
        mhAuthMode === 'password'
          ? {
              base_url: mhBaseUrl.trim(),
              username: mhUsername.trim() || undefined,
              password: mhPassword || undefined,
            }
          : {
              base_url: mhBaseUrl.trim(),
              access_token: mhToken.trim() || undefined,
            };
      const res = await api.putMediaHubConfig(payload);
      setOverview(res.overview);
      setMhPassword('');
      setMhToken('');
      setShowMediaHubForm(false);
      await loadBootstrap();
      if (res.probe_error) {
        showToast(`配置已保存，但连接测试失败：${res.probe_error}`, 'warn');
      } else {
        const sname = res.overview.media_hub_config?.server_name || 'QnapMediaHub';
        showToast(`已连接 ${sname} 媒体服务 MCP`);
      }
    } catch (err: any) {
      showToast(err?.message || '连接 QnapMediaHub 失败', 'error');
    } finally {
      setBusyKey(null);
    }
  }

  async function onTestMediaHub() {
    setBusyKey('mediahub:test');
    try {
      const res = await api.testMediaHub();
      setOverview(res.overview);
      if (res.probe_error) {
        showToast(`QnapMediaHub 连接失败：${res.probe_error}`, 'warn');
      } else {
        const cfg = res.overview.media_hub_config;
        showToast(
          `连接正常：${cfg.server_name || 'QnapMediaHub'}${cfg.server_version ? ` v${cfg.server_version}` : ''}`,
        );
      }
    } catch (err: any) {
      showToast(err?.message || '测试连接失败', 'error');
    } finally {
      setBusyKey(null);
    }
  }

  async function onDisconnectMediaHub() {
    setBusyKey('mediahub:disconnect');
    try {
      const next = await api.deleteMediaHubConfig();
      setOverview(next);
      setShowMediaHubForm(false);
      showToast('已断开 QnapMediaHub 媒体服务连接');
    } catch (err: any) {
      showToast(err?.message || '断开连接失败', 'error');
    } finally {
      setBusyKey(null);
    }
  }

  async function onSaveTransmissionConfig(e: Event) {
    e.preventDefault();
    const url = trBaseUrl.trim();
    if (!url) {
      showToast('请填写 Transmission RPC 服务地址', 'warn');
      return;
    }
    setBusyKey('transmission:save');
    try {
      const res = await api.putTransmissionConfig({
        base_url: url,
        rpc_path: trRpcPath.trim() || '/transmission/rpc',
        username: trUsername.trim(),
        password: trPassword || undefined,
      });
      setOverview(res.overview);
      setTrPassword('');
      setShowTransmissionForm(false);
      await loadBootstrap();
      if (res.probe_error) {
        showToast(`配置已保存，但连接测试失败：${res.probe_error}`, 'warn');
      } else {
        const ver = res.overview.transmission_config?.server_version;
        showToast(`已连接 Transmission${ver ? ` ${ver}` : ''}`);
      }
    } catch (err: any) {
      showToast(err?.message || '连接 Transmission 失败', 'error');
    } finally {
      setBusyKey(null);
    }
  }

  async function onTestTransmission() {
    setBusyKey('transmission:test');
    try {
      const res = await api.testTransmission();
      setOverview(res.overview);
      if (res.probe_error) {
        showToast(`Transmission 连接失败：${res.probe_error}`, 'warn');
      } else {
        const cfg = res.overview.transmission_config;
        showToast(
          `连接正常：Transmission${cfg.server_version ? ` ${cfg.server_version}` : ''}`,
        );
      }
    } catch (err: any) {
      showToast(err?.message || '测试连接失败', 'error');
    } finally {
      setBusyKey(null);
    }
  }

  async function onDisconnectTransmission() {
    setBusyKey('transmission:disconnect');
    try {
      const next = await api.deleteTransmissionConfig();
      setOverview(next);
      setShowTransmissionForm(false);
      showToast('已断开 Transmission PT 下载服务连接');
    } catch (err: any) {
      showToast(err?.message || '断开连接失败', 'error');
    } finally {
      setBusyKey(null);
    }
  }

  function openNewPtSiteForm() {
    setPtEditingId(null);
    setPtSiteId('');
    setPtSiteName('');
    setPtProfile('pthome');
    setPtOrigin('https://');
    setPtCookie('');
    setPtExpectedUid('');
    setPtProxyMode('direct');
    setPtProxyNodeId('');
    setPtProxyUrl('');
    setPtAllowExport(true);
    setPtEnabled(true);
    setShowPtSiteForm(true);
  }

  function openEditPtSiteForm(site: import('../types').PtSiteView) {
    setPtEditingId(site.id);
    setPtSiteId(site.id);
    setPtSiteName(site.name);
    setPtProfile(site.profile);
    setPtOrigin(site.origin);
    setPtCookie('');
    setPtExpectedUid(site.expected_account_id || '');
    if (site.proxy_node_id) {
      setPtProxyMode('node');
      setPtProxyNodeId(site.proxy_node_id);
      setPtProxyUrl('');
    } else if (site.proxy_url) {
      setPtProxyMode('custom');
      setPtProxyNodeId('');
      setPtProxyUrl(site.proxy_url);
    } else {
      setPtProxyMode('direct');
      setPtProxyNodeId('');
      setPtProxyUrl('');
    }
    setPtAllowExport(site.allow_export);
    setPtEnabled(site.enabled);
    setShowPtSiteForm(true);
  }

  async function onSavePtSite(e: Event) {
    e.preventDefault();
    const id = ptSiteId.trim().toLowerCase();
    if (!id) {
      showToast('请填写站点 ID（如 pthome）', 'warn');
      return;
    }
    if (!ptOrigin.trim()) {
      showToast('请填写站点地址（https://...）', 'warn');
      return;
    }
    if (ptProxyMode === 'node' && !ptProxyNodeId) {
      showToast('请选择一个订阅节点，或切回直连模式', 'warn');
      return;
    }
    setBusyKey('pt_sites:save');
    try {
      const res = await api.upsertPtSite({
        id,
        name: ptSiteName.trim() || undefined,
        profile: ptProfile,
        origin: ptOrigin.trim(),
        cookie: ptCookie.trim() || undefined,
        expected_account_id: ptExpectedUid.trim() || undefined,
        proxy_node_id: ptProxyMode === 'node' ? ptProxyNodeId : undefined,
        proxy_url: ptProxyMode === 'custom' ? ptProxyUrl.trim() || undefined : undefined,
        enabled: ptEnabled,
        allow_export: ptAllowExport,
        auto_grant_primary: true,
      });
      setOverview(res.overview);
      setPtCookie('');
      setShowPtSiteForm(false);
      await loadBootstrap();
      if (res.probe_error) {
        showToast(`站点 ${id} 已保存，但校验失败：${res.probe_error}`, 'warn');
      } else {
        showToast(`PT 站点 ${id} 已连接并校验通过`);
      }
    } catch (err: any) {
      showToast(err?.message || '保存 PT 站点失败', 'error');
    } finally {
      setBusyKey(null);
    }
  }

  async function onSavePtSubscription(e: Event) {
    e.preventDefault();
    const url = ptSubUrl.trim();
    if (!url) {
      showToast('请填写 Clash 订阅链接（https://...）', 'warn');
      return;
    }
    setBusyKey('pt_sub:save');
    try {
      const res = await api.putPtSubscription({ subscription_url: url, test_latency: true });
      setOverview(res.overview);
      setPtSubUrl('');
      const sub = res.overview.pt_sites_config.subscription;
      if (res.sync_error) {
        showToast(`订阅保存但同步失败：${res.sync_error}`, 'warn');
      } else {
        const okCount = sub.nodes.filter((n) => n.latency_ms !== null).length;
        showToast(`已同步 ${sub.nodes.length} 个可用节点（${okCount} 个测速连通）`);
      }
    } catch (err: any) {
      showToast(err?.message || '同步 Clash 订阅失败', 'error');
    } finally {
      setBusyKey(null);
    }
  }

  async function onSyncPtSubscription() {
    setBusyKey('pt_sub:sync');
    try {
      const res = await api.syncPtSubscription();
      setOverview(res.overview);
      const sub = res.overview.pt_sites_config.subscription;
      if (res.sync_error) {
        showToast(`刷新订阅失败：${res.sync_error}`, 'warn');
      } else {
        const okCount = sub.nodes.filter((n) => n.latency_ms !== null).length;
        showToast(`已刷新 ${sub.nodes.length} 个可用节点（${okCount} 个测速连通）`);
      }
    } catch (err: any) {
      showToast(err?.message || '刷新订阅失败', 'error');
    } finally {
      setBusyKey(null);
    }
  }

  async function onTestPtSubscription() {
    setBusyKey('pt_sub:test');
    try {
      const res = await api.testPtSubscription();
      setOverview(res.overview);
      showToast(`节点测速完成：${res.reachable}/${res.total} 个节点连通`);
    } catch (err: any) {
      showToast(err?.message || '节点测速失败', 'error');
    } finally {
      setBusyKey(null);
    }
  }

  async function onDeletePtSubscription() {
    setBusyKey('pt_sub:del');
    try {
      const next = await api.deletePtSubscription();
      setOverview(next);
      setShowPtSubPanel(false);
      showToast('已清除 Clash 订阅配置');
    } catch (err: any) {
      showToast(err?.message || '清除订阅失败', 'error');
    } finally {
      setBusyKey(null);
    }
  }

  function latencyColor(ms: number | null): string {
    if (ms === null) return 'var(--danger)';
    if (ms <= 500) return 'var(--accent)';
    if (ms <= 1500) return 'var(--warn)';
    return 'var(--danger)';
  }

  async function onTestPtSite(siteId: string) {
    setBusyKey(`pt_sites:test:${siteId}`);
    try {
      const res = await api.testPtSite(siteId);
      setOverview(res.overview);
      if (res.probe_error) {
        showToast(`站点 ${siteId} 校验失败：${res.probe_error}`, 'warn');
      } else {
        showToast(`站点 ${siteId} Cookie 有效`);
      }
    } catch (err: any) {
      showToast(err?.message || '测试站点失败', 'error');
    } finally {
      setBusyKey(null);
    }
  }

  async function onDeletePtSite(siteId: string) {
    setBusyKey(`pt_sites:del:${siteId}`);
    try {
      const next = await api.deletePtSite(siteId);
      setOverview(next);
      if (ptEditingId === siteId) setShowPtSiteForm(false);
      showToast(`已移除 PT 站点 ${siteId}`);
    } catch (err: any) {
      showToast(err?.message || '移除站点失败', 'error');
    } finally {
      setBusyKey(null);
    }
  }

  async function onSaveComposioConfig(e: Event) {
    e.preventDefault();
    setBusyKey('composio:config');
    try {
      const res = await api.putComposioConfig({
        api_key: compApiKey.trim() || undefined,
        entity_id: compEntityId.trim() || 'qnap-owner',
        base_url: compBaseUrl.trim() || 'https://backend.composio.dev/api/v3',
      });
      setOverview(res.overview);
      setCompApiKey('');
      setShowComposioKeyForm(false);
      if (res.sync_error) {
        showToast(`密钥已保存，但同步 Composio 账户失败：${res.sync_error}`, 'warn');
      } else {
        showToast('Composio 配置已保存并完成账户同步');
      }
    } catch (err: any) {
      showToast(err?.message || '保存 Composio 配置失败', 'error');
    } finally {
      setBusyKey(null);
    }
  }

  async function onSyncComposio() {
    setBusyKey('composio:sync');
    try {
      const next = await api.syncComposio();
      setOverview(next);
      const activeCount = next.composio_apps.filter((a) => a.connected).length;
      showToast(`Composio 已同步，当前 ${activeCount} 个已连接应用`);
    } catch (err: any) {
      showToast(err?.message || '同步 Composio 失败', 'error');
    } finally {
      setBusyKey(null);
    }
  }

  async function onConnectComposioApp(app: { toolkit_slug: string; display_name: string }) {
    if (!composioConfig?.configured) {
      setShowComposioKeyForm(true);
      window.setTimeout(() => compKeyInputRef.current?.focus(), 60);
      showToast('请先填写 Composio API Key，即可一键授权连接应用', 'warn');
      return;
    }
    setBusyKey(`composio:connect:${app.toolkit_slug}`);
    try {
      const res = await api.connectComposioApp(app.toolkit_slug, window.location.href);
      window.open(res.redirect_url, '_blank', 'noopener,noreferrer');
      showToast(`已打开 ${app.display_name} 授权页面，完成授权后点击右上角刷新同步`);
    } catch (err: any) {
      showToast(err?.message || `发起 ${app.display_name} 授权失败`, 'error');
    } finally {
      setBusyKey(null);
    }
  }

  async function onSearchComposioDirectory(append = false) {
    if (!composioConfig?.configured) {
      setShowComposioKeyForm(true);
      window.setTimeout(() => compKeyInputRef.current?.focus(), 60);
      showToast('请先填写 Composio API Key 后搜索官方全量应用目录', 'warn');
      return;
    }
    setDirLoading(true);
    try {
      const res = await api.searchComposioToolkits({
        search: dirQuery.trim() || undefined,
        limit: 24,
        cursor: append ? dirCursor || undefined : undefined,
      });
      setDirItems((prev) => (append ? [...prev, ...res.items] : res.items));
      setDirCursor(res.next_cursor || null);
      setDirLoaded(true);
    } catch (err: any) {
      showToast(err?.message || '查询 Composio 官方应用目录失败', 'error');
    } finally {
      setDirLoading(false);
    }
  }

  async function onDisconnectComposioApp(app: ComposioAppRecord) {
    setBusyKey(`composio:disc:${app.toolkit_slug}`);
    try {
      const next = await api.disconnectComposioApp(app.toolkit_slug);
      setOverview(next);
      showToast(`已断开 ${app.display_name} 连接`);
    } catch (err: any) {
      showToast(err?.message || '断开连接失败', 'error');
    } finally {
      setBusyKey(null);
    }
  }

  async function onSaveComposioBots(app: ComposioAppRecord, nextIds: string[]) {
    setBusyKey(`composio:bots:${app.toolkit_slug}`);
    try {
      await api.patchComposioAppBots(app.toolkit_slug, nextIds);
      setEditingAccessKey(null);
      await refreshOverview(true);
      showToast(`已更新 ${app.display_name} 的机器人访问权限`);
    } catch (err: any) {
      showToast(err?.message || '更新权限失败', 'error');
    } finally {
      setBusyKey(null);
    }
  }

  return (
    <div
      class="fixed inset-0 z-50 flex items-center justify-center p-3 sm:p-4 bg-black/65"
      onClick={() => (showAppCenter.value = false)}
    >
      <div
        class="w-full max-w-[920px] h-[min(730px,88vh)] flex flex-col rounded-2xl border shadow-2xl overflow-hidden"
        style={{ background: 'var(--bg-modal)', borderColor: 'var(--border-subtle)' }}
        onClick={(e) => e.stopPropagation()}
      >
        {/* Header (MausBot-style) */}
        <div
          class="px-5 pt-4 pb-3 border-b shrink-0 space-y-3"
          style={{ borderColor: 'var(--border-subtle)' }}
        >
          <div class="flex items-start justify-between gap-3">
            <div>
              <h2 class="text-base font-semibold tracking-tight">应用中心</h2>
              <p class="text-[11px] mt-0.5" style={{ color: 'var(--text-secondary)' }}>
                一键引用精选 Bot 模板，管理 Agent 可用的 MCP 服务器，或对接 Composio 连接云端应用。
              </p>
            </div>
            <div class="flex items-center gap-2 shrink-0">
              <div
                class="hidden sm:inline-flex items-center gap-2 px-2.5 py-1 rounded-full border text-[11px]"
                style={{
                  background: 'var(--bg-card)',
                  borderColor: 'var(--border-subtle)',
                  color: 'var(--text-secondary)',
                }}
              >
                <span class="inline-flex items-center gap-1" style={{ color: 'var(--accent)' }}>
                  <UiIcon name="server" size={12} />
                  <UiIcon name="plug" size={12} />
                  <UiIcon name="layers" size={12} />
                </span>
                <span>{totalConnectedCount} 个已就绪</span>
              </div>
              <button
                type="button"
                onClick={() => void refreshOverview()}
                disabled={loading}
                class="w-7 h-7 rounded-lg border inline-flex items-center justify-center cursor-pointer transition hover:opacity-100 opacity-80 disabled:opacity-40"
                style={{
                  background: 'var(--bg-card)',
                  borderColor: 'var(--border-subtle)',
                  color: 'var(--text-secondary)',
                }}
                title="刷新应用中心状态"
              >
                <UiIcon name="refresh" size={13} />
              </button>
              <button
                type="button"
                onClick={() => (showAppCenter.value = false)}
                class="w-7 h-7 rounded-lg inline-flex items-center justify-center cursor-pointer transition hover:opacity-100 opacity-75"
                style={{ color: 'var(--text-secondary)' }}
                title="关闭"
              >
                <UiIcon name="close" size={14} />
              </button>
            </div>
          </div>

          {/* Search bar */}
          <div class="relative">
            <span
              class="absolute left-3 top-1/2 -translate-y-1/2 pointer-events-none flex items-center"
              style={{ color: 'var(--text-muted)' }}
            >
              <UiIcon name="search" size={14} />
            </span>
            <input
              type="text"
              value={search}
              onInput={(e) => setSearch((e.target as HTMLInputElement).value)}
              placeholder="搜索 Bot 模板、MCP 服务或 Composio 应用..."
              class="w-full pl-9 pr-8 py-2 rounded-xl border text-xs outline-none transition"
              style={{
                background: 'var(--bg-input)',
                borderColor: 'var(--border-strong)',
                color: 'var(--text-primary)',
              }}
            />
            {search && (
              <button
                type="button"
                onClick={() => setSearch('')}
                class="absolute right-2.5 top-1/2 -translate-y-1/2 cursor-pointer flex items-center"
                style={{ color: 'var(--text-muted)' }}
              >
                <UiIcon name="close" size={12} />
              </button>
            )}
          </div>

          {/* Filter pills + quick actions */}
          <div class="flex flex-wrap items-center justify-between gap-2">
            <div class="flex flex-wrap items-center gap-1.5">
              {(
                [
                  { id: 'all', label: '全部' },
                  { id: 'templates', label: `Bot 模板 (${templates.length})` },
                  {
                    id: 'mcp',
                    label: `MCP 服务 (${builtinServices.length + customMcpServers.length})`,
                  },
                  { id: 'composio', label: `Composio (${composioApps.length})` },
                ] as const
              ).map((item) => {
                const active = tab === item.id;
                return (
                  <button
                    key={item.id}
                    type="button"
                    onClick={() => (appCenterTab.value = item.id)}
                    class="px-3 py-1 rounded-full text-[11px] font-medium cursor-pointer transition border"
                    style={{
                      background: active ? 'var(--text-primary)' : 'var(--bg-card)',
                      color: active ? 'var(--bg-app)' : 'var(--text-secondary)',
                      borderColor: active ? 'var(--text-primary)' : 'var(--border-subtle)',
                    }}
                  >
                    {item.label}
                  </button>
                );
              })}
            </div>

            <div class="flex items-center gap-1.5">
              <button
                type="button"
                onClick={openNewMcpForm}
                class="inline-flex items-center gap-1.5 px-2.5 py-1 rounded-lg border text-[11px] cursor-pointer transition"
                style={{
                  background: 'var(--bg-card)',
                  borderColor: 'var(--border-subtle)',
                  color: 'var(--text-primary)',
                }}
              >
                <UiIcon name="plus" size={12} />
                <span>添加 MCP 服务器</span>
              </button>
              <button
                type="button"
                onClick={() => {
                  appCenterTab.value = tab === 'all' ? 'all' : 'composio';
                  setShowComposioKeyForm((v) => !v);
                }}
                class="inline-flex items-center gap-1.5 px-2.5 py-1 rounded-lg border text-[11px] cursor-pointer transition"
                style={{
                  background: composioConfig?.configured ? 'var(--accent-soft)' : 'var(--bg-card)',
                  borderColor: composioConfig?.configured
                    ? 'var(--accent)'
                    : 'var(--border-subtle)',
                  color: composioConfig?.configured ? 'var(--accent)' : 'var(--text-secondary)',
                }}
              >
                <UiIcon name="key" size={12} />
                <span>{composioConfig?.configured ? 'Composio 已配置' : '配置 Composio 密钥'}</span>
              </button>
            </div>
          </div>
        </div>

        {/* Body */}
        <div class="flex-1 min-h-0 overflow-y-auto px-5 py-4 space-y-6 text-xs">
          {loading && !overview && (
            <div class="py-16 text-center" style={{ color: 'var(--text-muted)' }}>
              正在加载应用中心...
            </div>
          )}

          {/* Composio API Key Config Drawer */}
          {showComposioKeyForm && (
            <form
              onSubmit={onSaveComposioConfig}
              class="p-4 rounded-2xl border space-y-3"
              style={{ background: 'var(--bg-card)', borderColor: 'var(--accent)' }}
            >
              <div class="flex items-center justify-between">
                <div>
                  <div class="font-semibold text-xs flex items-center gap-1.5">
                    <UiIcon name="key" size={13} />
                    <span>对接 Composio（API Key 加密存入 vault.bin，只写不回显）</span>
                  </div>
                  <div class="text-[11px] mt-0.5" style={{ color: 'var(--text-secondary)' }}>
                    在{' '}
                    <a
                      href="https://app.composio.dev/settings"
                      target="_blank"
                      rel="noopener noreferrer"
                      class="underline"
                      style={{ color: 'var(--accent)' }}
                    >
                      app.composio.dev/settings
                    </a>{' '}
                    获取 Project API Key，保存后即可自动同步已连接账户并一键 OAuth 授权。
                  </div>
                </div>
                <button
                  type="button"
                  onClick={() => setShowComposioKeyForm(false)}
                  class="cursor-pointer p-1"
                  style={{ color: 'var(--text-muted)' }}
                >
                  <UiIcon name="close" size={13} />
                </button>
              </div>
              <div class="grid grid-cols-1 sm:grid-cols-3 gap-2.5">
                <div class="sm:col-span-2 space-y-1">
                  <label class="text-[11px]" style={{ color: 'var(--text-secondary)' }}>
                    Composio API Key {composioConfig?.configured ? '（已配置，留空保持不变）' : '*'}
                  </label>
                  <input
                    ref={compKeyInputRef}
                    type="password"
                    value={compApiKey}
                    onInput={(e) => setCompApiKey((e.target as HTMLInputElement).value)}
                    placeholder={
                      composioConfig?.configured
                        ? '输入新密钥以覆盖现有配置...'
                        : 'ak_xxxxxxxxxxxxxxxxxxxx'
                    }
                    class="w-full px-3 py-1.5 rounded-lg border outline-none text-xs"
                    style={{
                      background: 'var(--bg-input)',
                      borderColor: 'var(--border-strong)',
                      color: 'var(--text-primary)',
                    }}
                  />
                </div>
                <div class="space-y-1">
                  <label class="text-[11px]" style={{ color: 'var(--text-secondary)' }}>
                    Entity / User ID
                  </label>
                  <input
                    type="text"
                    value={compEntityId}
                    onInput={(e) => setCompEntityId((e.target as HTMLInputElement).value)}
                    placeholder="qnap-owner"
                    class="w-full px-3 py-1.5 rounded-lg border outline-none text-xs"
                    style={{
                      background: 'var(--bg-input)',
                      borderColor: 'var(--border-strong)',
                      color: 'var(--text-primary)',
                    }}
                  />
                </div>
              </div>
              <div class="flex flex-wrap items-center justify-between gap-2 pt-1">
                <input
                  type="text"
                  value={compBaseUrl}
                  onInput={(e) => setCompBaseUrl((e.target as HTMLInputElement).value)}
                  placeholder="https://backend.composio.dev/api/v3"
                  class="flex-1 min-w-[220px] px-3 py-1.5 rounded-lg border outline-none text-[11px] font-mono"
                  style={{
                    background: 'var(--bg-input)',
                    borderColor: 'var(--border-subtle)',
                    color: 'var(--text-secondary)',
                  }}
                />
                <div class="flex items-center gap-2">
                  <button
                    type="button"
                    onClick={() => setShowComposioKeyForm(false)}
                    class="px-3 py-1.5 rounded-lg border text-[11px] cursor-pointer"
                    style={{ borderColor: 'var(--border-subtle)', color: 'var(--text-secondary)' }}
                  >
                    取消
                  </button>
                  <button
                    type="submit"
                    disabled={busyKey === 'composio:config'}
                    class="px-3.5 py-1.5 rounded-lg text-[11px] font-medium cursor-pointer disabled:opacity-50"
                    style={{ background: 'var(--accent)', color: '#fff' }}
                  >
                    {busyKey === 'composio:config' ? '保存并同步中...' : '保存并同步'}
                  </button>
                </div>
              </div>
            </form>
          )}

          {/* Add / Edit Custom MCP Server Form */}
          {showMcpForm && (
            <form
              onSubmit={onSubmitMcpServer}
              class="p-4 rounded-2xl border space-y-3"
              style={{ background: 'var(--bg-card)', borderColor: 'var(--accent)' }}
            >
              <div class="flex items-center justify-between">
                <div class="font-semibold text-xs">
                  {mcpEditId ? '编辑自定义 MCP 服务器' : '添加自定义 MCP 服务器（Streamable HTTP）'}
                </div>
                <button
                  type="button"
                  onClick={() => setShowMcpForm(false)}
                  class="cursor-pointer p-1"
                  style={{ color: 'var(--text-muted)' }}
                >
                  <UiIcon name="close" size={13} />
                </button>
              </div>
              <div class="grid grid-cols-1 sm:grid-cols-2 gap-2.5">
                <div class="space-y-1">
                  <label class="text-[11px]" style={{ color: 'var(--text-secondary)' }}>
                    服务名称 *
                  </label>
                  <input
                    type="text"
                    required
                    value={mcpName}
                    onInput={(e) => setMcpName((e.target as HTMLInputElement).value)}
                    placeholder="如：HomeAssistant MCP / Context7"
                    class="w-full px-3 py-1.5 rounded-lg border outline-none text-xs"
                    style={{
                      background: 'var(--bg-input)',
                      borderColor: 'var(--border-strong)',
                      color: 'var(--text-primary)',
                    }}
                  />
                </div>
                <div class="space-y-1">
                  <label class="text-[11px]" style={{ color: 'var(--text-secondary)' }}>
                    MCP Endpoint URL *
                  </label>
                  <input
                    type="url"
                    required
                    value={mcpUrl}
                    onInput={(e) => setMcpUrl((e.target as HTMLInputElement).value)}
                    placeholder="https://example.com/mcp"
                    class="w-full px-3 py-1.5 rounded-lg border outline-none text-xs font-mono"
                    style={{
                      background: 'var(--bg-input)',
                      borderColor: 'var(--border-strong)',
                      color: 'var(--text-primary)',
                    }}
                  />
                </div>
                <div class="space-y-1">
                  <label class="text-[11px]" style={{ color: 'var(--text-secondary)' }}>
                    Bearer Token / API Key（可选，加密存 vault.bin）
                  </label>
                  <input
                    type="password"
                    value={mcpToken}
                    onInput={(e) => setMcpToken((e.target as HTMLInputElement).value)}
                    placeholder={mcpEditId ? '留空保持原有密钥' : '可选鉴权密钥'}
                    class="w-full px-3 py-1.5 rounded-lg border outline-none text-xs"
                    style={{
                      background: 'var(--bg-input)',
                      borderColor: 'var(--border-strong)',
                      color: 'var(--text-primary)',
                    }}
                  />
                </div>
                <div class="space-y-1">
                  <label class="text-[11px]" style={{ color: 'var(--text-secondary)' }}>
                    服务描述
                  </label>
                  <input
                    type="text"
                    value={mcpDesc}
                    onInput={(e) => setMcpDesc((e.target as HTMLInputElement).value)}
                    placeholder="简述该 MCP 提供的工具用途"
                    class="w-full px-3 py-1.5 rounded-lg border outline-none text-xs"
                    style={{
                      background: 'var(--bg-input)',
                      borderColor: 'var(--border-strong)',
                      color: 'var(--text-primary)',
                    }}
                  />
                </div>
              </div>
              <div class="space-y-1">
                <div class="text-[11px]" style={{ color: 'var(--text-secondary)' }}>
                  允许使用该 MCP 的机器人
                </div>
                <div class="flex flex-wrap gap-1.5">
                  {visibleBots.map((b) => {
                    const active = mcpAllowedBots.includes(b.id);
                    return (
                      <button
                        key={b.id}
                        type="button"
                        onClick={() =>
                          setMcpAllowedBots((prev) =>
                            prev.includes(b.id) ? prev.filter((x) => x !== b.id) : [...prev, b.id],
                          )
                        }
                        class="inline-flex items-center gap-1.5 px-2 py-1 rounded-lg border text-[11px] cursor-pointer"
                        style={{
                          background: active ? 'var(--accent-soft)' : 'var(--bg-app)',
                          borderColor: active ? 'var(--accent)' : 'var(--border-subtle)',
                          color: active ? 'var(--accent)' : 'var(--text-secondary)',
                        }}
                      >
                        <BotAvatar color={b.color} size="xs" isChief={b.id === 'xiaozhi'} />
                        <span>{b.name}</span>
                      </button>
                    );
                  })}
                </div>
              </div>
              <div class="flex justify-end gap-2 pt-1">
                <button
                  type="button"
                  onClick={() => setShowMcpForm(false)}
                  class="px-3 py-1.5 rounded-lg border text-[11px] cursor-pointer"
                  style={{ borderColor: 'var(--border-subtle)', color: 'var(--text-secondary)' }}
                >
                  取消
                </button>
                <button
                  type="submit"
                  disabled={busyKey === 'mcp:save'}
                  class="px-3.5 py-1.5 rounded-lg text-[11px] font-medium cursor-pointer disabled:opacity-50"
                  style={{ background: 'var(--accent)', color: '#fff' }}
                >
                  {busyKey === 'mcp:save' ? '连接探测中...' : '保存并探测工具'}
                </button>
              </div>
            </form>
          )}

          {/* SECTION 1: Curated Bot Templates */}
          {(tab === 'all' || tab === 'templates') && (
            <section class="space-y-3">
              <div class="flex flex-wrap items-center justify-between gap-2">
                <div>
                  <h3 class="text-[13px] font-semibold">推荐 Bot 模板</h3>
                  <p class="text-[11px]" style={{ color: 'var(--text-muted)' }}>
                    精选代表性角色，预设 SOUL.md 人设与工具权限，点击即可一键创建并开启对话
                  </p>
                </div>
                {tab === 'templates' && (
                  <div class="flex flex-wrap gap-1">
                    {templateCategories.map((cat) => (
                      <button
                        key={cat}
                        type="button"
                        onClick={() => setTplCategory(cat)}
                        class="px-2 py-0.5 rounded-full text-[10px] cursor-pointer border"
                        style={{
                          background: tplCategory === cat ? 'var(--accent-soft)' : 'transparent',
                          borderColor:
                            tplCategory === cat ? 'var(--accent)' : 'var(--border-subtle)',
                          color: tplCategory === cat ? 'var(--accent)' : 'var(--text-secondary)',
                        }}
                      >
                        {cat}
                      </button>
                    ))}
                  </div>
                )}
              </div>

              {filteredTemplates.length === 0 ? (
                <div
                  class="py-6 text-center rounded-xl border text-[11px]"
                  style={{ borderColor: 'var(--border-subtle)', color: 'var(--text-muted)' }}
                >
                  未找到匹配的 Bot 模板
                </div>
              ) : (
                <div class="grid grid-cols-1 md:grid-cols-2 gap-3">
                  {filteredTemplates.map((tpl) => {
                    const isBusy = busyKey === `tpl:${tpl.id}`;
                    const isPreview = previewTplId === tpl.id;
                    return (
                      <div
                        key={tpl.id}
                        class="p-3.5 rounded-2xl border flex flex-col justify-between gap-2.5 transition"
                        style={{
                          background: 'var(--bg-card)',
                          borderColor: 'var(--border-subtle)',
                        }}
                      >
                        <div class="flex items-start justify-between gap-3">
                          <div class="flex items-start gap-2.5 min-w-0">
                            <TemplateBadgeIcon templateId={tpl.id} color={tpl.color} size={40} />
                            <div class="min-w-0">
                              <div class="flex items-center gap-1.5 flex-wrap">
                                <span class="font-semibold text-xs truncate">{tpl.name}</span>
                                <span
                                  class="px-1.5 py-0 rounded text-[10px]"
                                  style={{
                                    background: 'var(--bg-app)',
                                    color: 'var(--text-muted)',
                                  }}
                                >
                                  {tpl.category}
                                </span>
                              </div>
                              <p
                                class="text-[11px] mt-0.5 leading-relaxed line-clamp-2"
                                style={{ color: 'var(--text-secondary)' }}
                              >
                                {tpl.tagline}
                              </p>
                            </div>
                          </div>

                          <button
                            type="button"
                            disabled={isBusy}
                            onClick={() => void onInstallTemplate(tpl)}
                            class="px-3 py-1.5 rounded-xl text-[11px] font-medium shrink-0 cursor-pointer transition disabled:opacity-50"
                            style={{
                              background: 'var(--accent)',
                              color: '#fff',
                            }}
                          >
                            {isBusy ? '创建中...' : '一键引用'}
                          </button>
                        </div>

                        <div class="flex items-center justify-between gap-2 text-[10px]">
                          <div class="flex flex-wrap items-center gap-1">
                            <span
                              class="px-1.5 py-0.5 rounded-md"
                              style={{
                                background: 'var(--bg-app)',
                                color: 'var(--text-secondary)',
                              }}
                            >
                              内置工具 {tpl.recommended_tools.length}
                            </span>
                            {tpl.recommended_apps.map((slug) => (
                              <span
                                key={slug}
                                class="px-1.5 py-0.5 rounded-md"
                                style={{
                                  background: 'var(--accent-soft)',
                                  color: 'var(--accent)',
                                }}
                              >
                                +{slug}
                              </span>
                            ))}
                          </div>
                          <button
                            type="button"
                            onClick={() => setPreviewTplId(isPreview ? null : tpl.id)}
                            class="underline cursor-pointer shrink-0"
                            style={{ color: 'var(--text-muted)' }}
                          >
                            {isPreview ? '收起人设' : '查看人设'}
                          </button>
                        </div>

                        {isPreview && (
                          <pre
                            class="p-2.5 rounded-xl text-[11px] whitespace-pre-wrap leading-relaxed border"
                            style={{
                              background: 'var(--bg-app)',
                              borderColor: 'var(--border-subtle)',
                              color: 'var(--text-secondary)',
                            }}
                          >
                            {tpl.soul_md}
                          </pre>
                        )}
                      </div>
                    );
                  })}
                </div>
              )}
            </section>
          )}

          {/* SECTION 2: Agent Available MCP Services (Built-in + Custom) */}
          {(tab === 'all' || tab === 'mcp') && (
            <section class="space-y-3">
              <div class="flex items-center justify-between gap-2">
                <div>
                  <h3 class="text-[13px] font-semibold">Agent 已可用 MCP 服务</h3>
                  <p class="text-[11px]" style={{ color: 'var(--text-muted)' }}>
                    包含内置 NAS / 文件 / 记忆工具服务，以及你接入的外部 Streamable HTTP MCP 服务器
                  </p>
                </div>
                <button
                  type="button"
                  onClick={openNewMcpForm}
                  class="text-[11px] underline cursor-pointer shrink-0"
                  style={{ color: 'var(--accent)' }}
                >
                  + 添加外部 MCP
                </button>
              </div>

              <div class="grid grid-cols-1 md:grid-cols-2 gap-3">
                {/* Built-in MCP Services */}
                {filteredBuiltinMcp.map((srv) => {
                  const accessKey = `builtin:${srv.id}`;
                  const expanded = expandedServiceId === accessKey;
                  const editing = editingAccessKey === accessKey;
                  const isMediaHub = srv.id === 'builtin-qnap-media-hub';
                  const mhConnected = isMediaHub && mediaHubConfig?.status === 'connected';
                  const mhError = isMediaHub && mediaHubConfig?.status === 'error';
                  const isTransmission = srv.id === 'builtin-transmission';
                  const trConnected = isTransmission && transmissionConfig?.status === 'connected';
                  const trError = isTransmission && transmissionConfig?.status === 'error';
                  const isPtSites = srv.id === 'builtin-pt-sites';
                  const ptConnected = isPtSites && (ptSitesConfig?.connected_count ?? 0) > 0;
                  const ptError =
                    isPtSites &&
                    (ptSitesConfig?.sites ?? []).some((s) => s.enabled && s.status === 'error');
                  const isExternalBuiltin = isMediaHub || isTransmission || isPtSites;
                  const extConnected = mhConnected || trConnected || ptConnected;
                  const extError = mhError || trError || ptError;
                  return (
                    <div
                      key={srv.id}
                      class="p-3.5 rounded-2xl border flex flex-col gap-2"
                      style={{
                        background: 'var(--bg-card)',
                        borderColor: extError ? 'var(--warn)' : 'var(--border-subtle)',
                      }}
                    >
                      <div class="flex items-start justify-between gap-2">
                        <div class="flex items-start gap-2.5 min-w-0">
                          <McpServiceBadgeIcon serviceId={srv.id} size={38} />
                          <div class="min-w-0">
                            <div class="flex items-center gap-1.5 flex-wrap">
                              <span class="font-semibold text-xs">{srv.name}</span>
                              {(!isExternalBuiltin || extConnected) && (
                                <span
                                  style={{ color: 'var(--accent)' }}
                                  title={
                                    isMediaHub
                                      ? '已连接 QnapMediaHub'
                                      : isTransmission
                                        ? '已连接 Transmission'
                                        : isPtSites
                                          ? `已连接 ${ptSitesConfig?.connected_count ?? 0} 个 PT 站点`
                                          : '内置就绪'
                                  }
                                >
                                  <UiIcon name="check" size={12} />
                                </span>
                              )}
                              {extError && (
                                <span style={{ color: 'var(--warn)' }} title="连接异常">
                                  <UiIcon name="warning" size={12} />
                                </span>
                              )}
                              {renderBotEmojiStack(srv.enabled_bot_ids)}
                            </div>
                            {isMediaHub && mediaHubConfig && (
                              <div
                                class="text-[10px] font-mono truncate mt-0.5"
                                style={{ color: 'var(--text-muted)' }}
                                title={mediaHubConfig.base_url}
                              >
                                {mediaHubConfig.base_url}
                                {mhConnected && mediaHubConfig.server_version
                                  ? ` · v${mediaHubConfig.server_version}`
                                  : ''}
                                {mhConnected && mediaHubConfig.username
                                  ? ` · ${mediaHubConfig.username}`
                                  : ''}
                              </div>
                            )}
                            {isTransmission && transmissionConfig && (
                              <div
                                class="text-[10px] font-mono truncate mt-0.5"
                                style={{ color: 'var(--text-muted)' }}
                                title={`${transmissionConfig.base_url}${transmissionConfig.rpc_path}`}
                              >
                                {transmissionConfig.base_url}
                                {transmissionConfig.rpc_path}
                                {trConnected && transmissionConfig.server_version
                                  ? ` · ${transmissionConfig.server_version}`
                                  : ''}
                                {trConnected && transmissionConfig.download_dir
                                  ? ` · ${transmissionConfig.download_dir}`
                                  : ''}
                              </div>
                            )}
                            {isPtSites && ptSitesConfig && (
                              <div
                                class="text-[10px] font-mono truncate mt-0.5"
                                style={{ color: 'var(--text-muted)' }}
                              >
                                {ptSitesConfig.site_count > 0
                                  ? `已配置 ${ptSitesConfig.site_count} 个站点 · ${ptSitesConfig.connected_count} 个在线`
                                  : '尚未配置 PT 站点（支持 NexusPHP / UNIT3D / TBDev）'}
                              </div>
                            )}
                            <p
                              class="text-[11px] mt-0.5 leading-snug"
                              style={{ color: 'var(--text-secondary)' }}
                            >
                              {srv.description}
                            </p>
                          </div>
                        </div>
                        <button
                          type="button"
                          onClick={() => setExpandedServiceId(expanded ? null : accessKey)}
                          class="inline-flex items-center gap-1 px-2 py-1 rounded-lg border text-[10px] shrink-0 cursor-pointer"
                          style={{
                            background: 'var(--bg-app)',
                            borderColor: 'var(--border-subtle)',
                            color: 'var(--text-secondary)',
                          }}
                        >
                          <span>{srv.tools.length} 个工具</span>
                          <UiIcon name={expanded ? 'chevronUp' : 'chevronDown'} size={11} />
                        </button>
                      </div>

                      {isMediaHub && mediaHubConfig?.last_error && (
                        <div
                          class="px-2.5 py-1.5 rounded-lg text-[10px] break-all"
                          style={{ background: 'var(--warn-soft)', color: 'var(--warn)' }}
                        >
                          {mediaHubConfig.last_error}
                        </div>
                      )}
                      {isTransmission && transmissionConfig?.last_error && (
                        <div
                          class="px-2.5 py-1.5 rounded-lg text-[10px] break-all"
                          style={{ background: 'var(--warn-soft)', color: 'var(--warn)' }}
                        >
                          {transmissionConfig.last_error}
                        </div>
                      )}

                      <div class="flex items-center justify-between gap-2 text-[11px] pt-0.5">
                        <div class="truncate" style={{ color: 'var(--text-muted)' }}>
                          使用：{renderBotNamesSummary(srv.enabled_bot_ids)}
                        </div>
                        <button
                          type="button"
                          onClick={() => setEditingAccessKey(editing ? null : accessKey)}
                          class="underline cursor-pointer shrink-0"
                          style={{ color: 'var(--accent)' }}
                        >
                          {editing ? '收起' : '更改'}
                        </button>
                      </div>

                      <div
                        class="flex items-center justify-between gap-2 text-[10px] pt-1 border-t"
                        style={{ borderColor: 'var(--border-subtle)', color: 'var(--text-muted)' }}
                      >
                        {isMediaHub ? (
                          <>
                            <span
                              class="inline-flex items-center gap-1"
                              style={{
                                color: mhConnected
                                  ? 'var(--accent)'
                                  : mhError
                                    ? 'var(--warn)'
                                    : 'var(--text-muted)',
                              }}
                            >
                              {mhConnected && <UiIcon name="check" size={11} />}
                              {mhError && <UiIcon name="warning" size={11} />}
                              <span>
                                {mhConnected
                                  ? `插件直连 · ${mediaHubConfig?.server_name || '已连接'}`
                                  : mhError
                                    ? '连接异常'
                                    : '未配置连接'}
                              </span>
                            </span>
                            <div class="flex items-center gap-2 shrink-0">
                              <button
                                type="button"
                                onClick={() => setShowMediaHubForm((v) => !v)}
                                class="underline cursor-pointer"
                                style={{ color: 'var(--accent)' }}
                              >
                                {showMediaHubForm
                                  ? '收起配置'
                                  : mediaHubConfig?.configured
                                    ? '编辑连接'
                                    : '配置连接'}
                              </button>
                              {mediaHubConfig?.configured && (
                                <>
                                  <button
                                    type="button"
                                    disabled={busyKey === 'mediahub:test'}
                                    onClick={() => void onTestMediaHub()}
                                    class="underline cursor-pointer disabled:opacity-50"
                                    style={{ color: 'var(--text-secondary)' }}
                                  >
                                    {busyKey === 'mediahub:test' ? '测试中...' : '测试'}
                                  </button>
                                  <button
                                    type="button"
                                    disabled={busyKey === 'mediahub:disconnect'}
                                    onClick={() => void onDisconnectMediaHub()}
                                    class="underline cursor-pointer disabled:opacity-50"
                                    style={{ color: 'var(--danger)' }}
                                  >
                                    断开
                                  </button>
                                </>
                              )}
                            </div>
                          </>
                        ) : isTransmission ? (
                          <>
                            <span
                              class="inline-flex items-center gap-1"
                              style={{
                                color: trConnected
                                  ? 'var(--accent)'
                                  : trError
                                    ? 'var(--warn)'
                                    : 'var(--text-muted)',
                              }}
                            >
                              {trConnected && <UiIcon name="check" size={11} />}
                              {trError && <UiIcon name="warning" size={11} />}
                              <span>
                                {trConnected
                                  ? `RPC 已连接${transmissionConfig?.rpc_version ? ` · v${transmissionConfig.rpc_version}` : ''}`
                                  : trError
                                    ? '连接异常'
                                    : '未配置连接'}
                              </span>
                            </span>
                            <div class="flex items-center gap-2 shrink-0">
                              <button
                                type="button"
                                onClick={() => setShowTransmissionForm((v) => !v)}
                                class="underline cursor-pointer"
                                style={{ color: 'var(--accent)' }}
                              >
                                {showTransmissionForm
                                  ? '收起配置'
                                  : transmissionConfig?.configured
                                    ? '编辑连接'
                                    : '配置连接'}
                              </button>
                              {transmissionConfig?.configured && (
                                <>
                                  <button
                                    type="button"
                                    disabled={busyKey === 'transmission:test'}
                                    onClick={() => void onTestTransmission()}
                                    class="underline cursor-pointer disabled:opacity-50"
                                    style={{ color: 'var(--text-secondary)' }}
                                  >
                                    {busyKey === 'transmission:test' ? '测试中...' : '测试'}
                                  </button>
                                  <button
                                    type="button"
                                    disabled={busyKey === 'transmission:disconnect'}
                                    onClick={() => void onDisconnectTransmission()}
                                    class="underline cursor-pointer disabled:opacity-50"
                                    style={{ color: 'var(--danger)' }}
                                  >
                                    断开
                                  </button>
                                </>
                              )}
                            </div>
                          </>
                        ) : isPtSites ? (
                          <>
                            <span
                              class="inline-flex items-center gap-1"
                              style={{
                                color: ptConnected
                                  ? 'var(--accent)'
                                  : ptError
                                    ? 'var(--warn)'
                                    : 'var(--text-muted)',
                              }}
                            >
                              {ptConnected && <UiIcon name="check" size={11} />}
                              {ptError && !ptConnected && <UiIcon name="warning" size={11} />}
                              <span>
                                {ptConnected
                                  ? `在线 ${ptSitesConfig?.connected_count ?? 0}/${ptSitesConfig?.site_count ?? 0}`
                                  : ptError
                                    ? '站点异常'
                                    : '未配置站点'}
                              </span>
                            </span>
                            <div class="flex items-center gap-2.5">
                              <button
                                type="button"
                                onClick={() => setShowPtSubPanel((v) => !v)}
                                class="underline cursor-pointer"
                                style={{ color: 'var(--text-secondary)' }}
                              >
                                {showPtSubPanel
                                  ? '收起订阅'
                                  : ptSitesConfig?.subscription?.configured
                                    ? `订阅代理 (${ptSitesConfig.subscription.nodes.length})`
                                    : 'Clash 订阅'}
                              </button>
                              <button
                                type="button"
                                onClick={() =>
                                  showPtSiteForm ? setShowPtSiteForm(false) : openNewPtSiteForm()
                                }
                                class="underline cursor-pointer"
                                style={{ color: 'var(--accent)' }}
                              >
                                {showPtSiteForm ? '收起表单' : '添加站点'}
                              </button>
                            </div>
                          </>
                        ) : (
                          <>
                            <span class="inline-flex items-center gap-1" style={{ color: 'var(--accent)' }}>
                              <UiIcon name="check" size={11} />
                              <span>内置 · active</span>
                            </span>
                            <span>{srv.category}</span>
                          </>
                        )}
                      </div>

                      {isMediaHub && showMediaHubForm && (
                        <form
                          onSubmit={onSaveMediaHubConfig}
                          class="p-3 rounded-xl border space-y-2.5"
                          style={{
                            background: 'var(--bg-app)',
                            borderColor: 'var(--accent)',
                          }}
                        >
                          <div class="flex items-center justify-between gap-2">
                            <span class="font-medium text-[11px]" style={{ color: 'var(--text-primary)' }}>
                              连接 QnapMediaHub 插件（凭据加密存入 vault.bin）
                            </span>
                            <div class="inline-flex rounded-lg border overflow-hidden text-[10px]" style={{ borderColor: 'var(--border-subtle)' }}>
                              <button
                                type="button"
                                onClick={() => setMhAuthMode('password')}
                                class="px-2 py-0.5 cursor-pointer"
                                style={{
                                  background: mhAuthMode === 'password' ? 'var(--accent)' : 'transparent',
                                  color: mhAuthMode === 'password' ? '#fff' : 'var(--text-secondary)',
                                }}
                              >
                                账号密码
                              </button>
                              <button
                                type="button"
                                onClick={() => setMhAuthMode('token')}
                                class="px-2 py-0.5 cursor-pointer"
                                style={{
                                  background: mhAuthMode === 'token' ? 'var(--accent)' : 'transparent',
                                  color: mhAuthMode === 'token' ? '#fff' : 'var(--text-secondary)',
                                }}
                              >
                                Token
                              </button>
                            </div>
                          </div>

                          <div class="space-y-1">
                            <label class="text-[10px]" style={{ color: 'var(--text-secondary)' }}>
                              服务地址（同台 NAS 默认 http://127.0.0.1:8620）
                            </label>
                            <input
                              type="url"
                              required
                              value={mhBaseUrl}
                              onInput={(e) => setMhBaseUrl((e.target as HTMLInputElement).value)}
                              placeholder="http://127.0.0.1:8620"
                              class="w-full px-2.5 py-1.5 rounded-lg border outline-none text-[11px] font-mono"
                              style={{
                                background: 'var(--bg-input)',
                                borderColor: 'var(--border-strong)',
                                color: 'var(--text-primary)',
                              }}
                            />
                          </div>

                          {mhAuthMode === 'password' ? (
                            <div class="grid grid-cols-1 sm:grid-cols-2 gap-2">
                              <div class="space-y-1">
                                <label class="text-[10px]" style={{ color: 'var(--text-secondary)' }}>
                                  管理员用户名
                                </label>
                                <input
                                  type="text"
                                  value={mhUsername}
                                  onInput={(e) => setMhUsername((e.target as HTMLInputElement).value)}
                                  placeholder="admin"
                                  class="w-full px-2.5 py-1.5 rounded-lg border outline-none text-[11px]"
                                  style={{
                                    background: 'var(--bg-input)',
                                    borderColor: 'var(--border-strong)',
                                    color: 'var(--text-primary)',
                                  }}
                                />
                              </div>
                              <div class="space-y-1">
                                <label class="text-[10px]" style={{ color: 'var(--text-secondary)' }}>
                                  密码（仅用于换取 Token，不落盘）
                                </label>
                                <input
                                  type="password"
                                  value={mhPassword}
                                  onInput={(e) => setMhPassword((e.target as HTMLInputElement).value)}
                                  placeholder={mediaHubConfig?.configured ? '留空沿用已有 Token' : '输入管理员密码'}
                                  class="w-full px-2.5 py-1.5 rounded-lg border outline-none text-[11px]"
                                  style={{
                                    background: 'var(--bg-input)',
                                    borderColor: 'var(--border-strong)',
                                    color: 'var(--text-primary)',
                                  }}
                                />
                              </div>
                            </div>
                          ) : (
                            <div class="space-y-1">
                              <label class="text-[10px]" style={{ color: 'var(--text-secondary)' }}>
                                访问令牌（X-Emby-Token / X-Plex-Token）
                              </label>
                              <input
                                type="password"
                                value={mhToken}
                                onInput={(e) => setMhToken((e.target as HTMLInputElement).value)}
                                placeholder={mediaHubConfig?.configured ? '留空保持原有 Token' : '粘贴 QnapMediaHub 访问令牌'}
                                class="w-full px-2.5 py-1.5 rounded-lg border outline-none text-[11px] font-mono"
                                style={{
                                  background: 'var(--bg-input)',
                                  borderColor: 'var(--border-strong)',
                                  color: 'var(--text-primary)',
                                }}
                              />
                            </div>
                          )}

                          <div class="flex items-center justify-end gap-2 pt-0.5">
                            <button
                              type="button"
                              onClick={() => setShowMediaHubForm(false)}
                              class="px-2.5 py-1 rounded-lg border text-[11px] cursor-pointer"
                              style={{ borderColor: 'var(--border-subtle)', color: 'var(--text-secondary)' }}
                            >
                              取消
                            </button>
                            <button
                              type="submit"
                              disabled={busyKey === 'mediahub:save'}
                              class="px-3 py-1 rounded-lg text-[11px] font-medium cursor-pointer disabled:opacity-50"
                              style={{ background: 'var(--accent)', color: '#fff' }}
                            >
                              {busyKey === 'mediahub:save' ? '连接测试中...' : '保存并连接'}
                            </button>
                          </div>
                        </form>
                      )}

                      {isTransmission && showTransmissionForm && (
                        <form
                          onSubmit={onSaveTransmissionConfig}
                          class="p-3 rounded-xl border space-y-2.5"
                          style={{
                            background: 'var(--bg-app)',
                            borderColor: 'var(--accent)',
                          }}
                        >
                          <div class="flex items-center justify-between gap-2">
                            <span class="font-medium text-[11px]" style={{ color: 'var(--text-primary)' }}>
                              连接 Transmission RPC（密码加密存入 vault.bin）
                            </span>
                          </div>

                          <div class="grid grid-cols-1 sm:grid-cols-3 gap-2">
                            <div class="sm:col-span-2 space-y-1">
                              <label class="text-[10px]" style={{ color: 'var(--text-secondary)' }}>
                                服务地址（默认 http://127.0.0.1:9091）
                              </label>
                              <input
                                type="url"
                                required
                                value={trBaseUrl}
                                onInput={(e) => setTrBaseUrl((e.target as HTMLInputElement).value)}
                                placeholder="http://127.0.0.1:9091"
                                class="w-full px-2.5 py-1.5 rounded-lg border outline-none text-[11px] font-mono"
                                style={{
                                  background: 'var(--bg-input)',
                                  borderColor: 'var(--border-strong)',
                                  color: 'var(--text-primary)',
                                }}
                              />
                            </div>
                            <div class="space-y-1">
                              <label class="text-[10px]" style={{ color: 'var(--text-secondary)' }}>
                                RPC 路径
                              </label>
                              <input
                                type="text"
                                value={trRpcPath}
                                onInput={(e) => setTrRpcPath((e.target as HTMLInputElement).value)}
                                placeholder="/transmission/rpc"
                                class="w-full px-2.5 py-1.5 rounded-lg border outline-none text-[11px] font-mono"
                                style={{
                                  background: 'var(--bg-input)',
                                  borderColor: 'var(--border-strong)',
                                  color: 'var(--text-primary)',
                                }}
                              />
                            </div>
                          </div>

                          <div class="grid grid-cols-1 sm:grid-cols-2 gap-2">
                            <div class="space-y-1">
                              <label class="text-[10px]" style={{ color: 'var(--text-secondary)' }}>
                                用户名（无认证可留空）
                              </label>
                              <input
                                type="text"
                                value={trUsername}
                                onInput={(e) => setTrUsername((e.target as HTMLInputElement).value)}
                                placeholder="transmission"
                                class="w-full px-2.5 py-1.5 rounded-lg border outline-none text-[11px]"
                                style={{
                                  background: 'var(--bg-input)',
                                  borderColor: 'var(--border-strong)',
                                  color: 'var(--text-primary)',
                                }}
                              />
                            </div>
                            <div class="space-y-1">
                              <label class="text-[10px]" style={{ color: 'var(--text-secondary)' }}>
                                密码（无认证可留空）
                              </label>
                              <input
                                type="password"
                                value={trPassword}
                                onInput={(e) => setTrPassword((e.target as HTMLInputElement).value)}
                                placeholder={
                                  transmissionConfig?.has_password
                                    ? '留空保持原有密码'
                                    : '输入 RPC 密码（可选）'
                                }
                                class="w-full px-2.5 py-1.5 rounded-lg border outline-none text-[11px]"
                                style={{
                                  background: 'var(--bg-input)',
                                  borderColor: 'var(--border-strong)',
                                  color: 'var(--text-primary)',
                                }}
                              />
                            </div>
                          </div>

                          <div class="flex items-center justify-end gap-2 pt-0.5">
                            <button
                              type="button"
                              onClick={() => setShowTransmissionForm(false)}
                              class="px-2.5 py-1 rounded-lg border text-[11px] cursor-pointer"
                              style={{ borderColor: 'var(--border-subtle)', color: 'var(--text-secondary)' }}
                            >
                              取消
                            </button>
                            <button
                              type="submit"
                              disabled={busyKey === 'transmission:save'}
                              class="px-3 py-1 rounded-lg text-[11px] font-medium cursor-pointer disabled:opacity-50"
                              style={{ background: 'var(--accent)', color: '#fff' }}
                            >
                              {busyKey === 'transmission:save' ? '连接测试中...' : '保存并连接'}
                            </button>
                          </div>
                        </form>
                      )}

                      {isPtSites && showPtSubPanel && (
                        <div
                          class="p-3 rounded-xl border space-y-2.5"
                          style={{
                            background: 'var(--bg-app)',
                            borderColor: 'var(--border-strong)',
                          }}
                        >
                          <div class="flex items-center justify-between gap-2 flex-wrap">
                            <span
                              class="font-medium text-[11px]"
                              style={{ color: 'var(--text-primary)' }}
                            >
                              Clash VPN 订阅代理池（订阅与凭据加密存 vault.bin）
                            </span>
                            {ptSitesConfig?.subscription?.configured && (
                              <div class="flex items-center gap-2 text-[10px]">
                                <button
                                  type="button"
                                  disabled={busyKey === 'pt_sub:test'}
                                  onClick={() => void onTestPtSubscription()}
                                  class="underline cursor-pointer disabled:opacity-50"
                                  style={{ color: 'var(--accent)' }}
                                >
                                  {busyKey === 'pt_sub:test' ? '测速中...' : '全部测速'}
                                </button>
                                <button
                                  type="button"
                                  disabled={busyKey === 'pt_sub:sync'}
                                  onClick={() => void onSyncPtSubscription()}
                                  class="underline cursor-pointer disabled:opacity-50"
                                  style={{ color: 'var(--text-secondary)' }}
                                >
                                  {busyKey === 'pt_sub:sync' ? '同步中...' : '刷新订阅'}
                                </button>
                                <button
                                  type="button"
                                  disabled={busyKey === 'pt_sub:del'}
                                  onClick={() => void onDeletePtSubscription()}
                                  class="underline cursor-pointer disabled:opacity-50"
                                  style={{ color: 'var(--danger)' }}
                                >
                                  清除
                                </button>
                              </div>
                            )}
                          </div>

                          <form onSubmit={onSavePtSubscription} class="flex items-center gap-2">
                            <input
                              type="url"
                              required
                              value={ptSubUrl}
                              onInput={(e) => setPtSubUrl((e.target as HTMLInputElement).value)}
                              placeholder={
                                ptSitesConfig?.subscription?.configured
                                  ? `已保存 (${ptSitesConfig.subscription.source_host || '已加密'})，输入新链接可替换`
                                  : '粘贴 Clash 订阅链接 https://...'
                              }
                              class="flex-1 min-w-0 px-2.5 py-1.5 rounded-lg border outline-none text-[11px] font-mono"
                              style={{
                                background: 'var(--bg-input)',
                                borderColor: 'var(--border-strong)',
                                color: 'var(--text-primary)',
                              }}
                            />
                            <button
                              type="submit"
                              disabled={busyKey === 'pt_sub:save'}
                              class="px-2.5 py-1.5 rounded-lg text-[11px] font-medium shrink-0 cursor-pointer disabled:opacity-50"
                              style={{ background: 'var(--accent)', color: '#fff' }}
                            >
                              {busyKey === 'pt_sub:save' ? '同步测速中...' : '同步并测速'}
                            </button>
                          </form>

                          {ptSitesConfig?.subscription?.last_error && (
                            <div
                              class="px-2 py-1 rounded-lg text-[10px] break-all"
                              style={{ background: 'var(--warn-soft)', color: 'var(--warn)' }}
                            >
                              {ptSitesConfig.subscription.last_error}
                            </div>
                          )}

                          {ptSitesConfig?.subscription?.configured && (
                            <div class="space-y-1.5">
                              <div
                                class="flex items-center justify-between text-[10px]"
                                style={{ color: 'var(--text-muted)' }}
                              >
                                <span>
                                  可用节点 {ptSitesConfig.subscription.nodes.length} /{' '}
                                  {ptSitesConfig.subscription.total_in_feed}
                                  {ptSitesConfig.subscription.skipped_unsupported > 0
                                    ? `（已跳过 ${ptSitesConfig.subscription.skipped_unsupported} 个非标准 HTTPS/SOCKS5 节点）`
                                    : ''}
                                </span>
                              </div>
                              {ptSitesConfig.subscription.nodes.length > 0 && (
                                <div class="max-h-40 overflow-y-auto space-y-1 pr-0.5">
                                  {ptSitesConfig.subscription.nodes.map((node) => (
                                    <div
                                      key={node.id}
                                      class="px-2 py-1 rounded-lg border flex items-center justify-between gap-2 text-[10px]"
                                      style={{
                                        background: 'var(--bg-card)',
                                        borderColor: 'var(--border-subtle)',
                                      }}
                                    >
                                      <div class="flex items-center gap-1.5 min-w-0">
                                        <span class="truncate font-medium">{node.name}</span>
                                        <code
                                          class="text-[9px] font-mono px-1 rounded shrink-0"
                                          style={{
                                            background: 'var(--bg-app)',
                                            color: 'var(--text-muted)',
                                          }}
                                        >
                                          {node.scheme}
                                        </code>
                                      </div>
                                      <span
                                        class="font-mono shrink-0"
                                        style={{
                                          color: node.last_tested_at
                                            ? latencyColor(node.latency_ms)
                                            : 'var(--text-muted)',
                                        }}
                                        title={node.last_error || undefined}
                                      >
                                        {node.latency_ms !== null
                                          ? `${node.latency_ms} ms`
                                          : node.last_tested_at
                                            ? '不可用'
                                            : '未测速'}
                                      </span>
                                    </div>
                                  ))}
                                </div>
                              )}
                            </div>
                          )}
                        </div>
                      )}

                      {isPtSites && (ptSitesConfig?.sites.length ?? 0) > 0 && (
                        <div class="space-y-1.5">
                          {ptSitesConfig!.sites.map((site) => (
                            <div
                              key={site.id}
                              class="px-2.5 py-2 rounded-xl border flex flex-col gap-1"
                              style={{
                                background: 'var(--bg-app)',
                                borderColor:
                                  site.status === 'error'
                                    ? 'var(--warn)'
                                    : 'var(--border-subtle)',
                              }}
                            >
                              <div class="flex items-center justify-between gap-2 text-[11px]">
                                <div class="flex items-center gap-1.5 min-w-0 flex-wrap">
                                  <span
                                    class="w-1.5 h-1.5 rounded-full shrink-0"
                                    style={{
                                      background:
                                        site.status === 'connected'
                                          ? 'var(--accent)'
                                          : site.status === 'error'
                                            ? 'var(--warn)'
                                            : 'var(--text-muted)',
                                    }}
                                  />
                                  <span class="font-medium truncate">{site.name || site.id}</span>
                                  <code
                                    class="text-[10px] font-mono px-1 rounded"
                                    style={{
                                      background: 'var(--bg-card)',
                                      color: 'var(--text-muted)',
                                    }}
                                  >
                                    {site.profile}
                                  </code>
                                  {site.allow_export && (
                                    <span
                                      class="text-[9px] px-1 rounded"
                                      style={{
                                        background: 'var(--accent-soft)',
                                        color: 'var(--accent)',
                                      }}
                                    >
                                      可解析种子
                                    </span>
                                  )}
                                  {site.last_username && (
                                    <span
                                      class="text-[10px] truncate"
                                      style={{ color: 'var(--text-secondary)' }}
                                    >
                                      @{site.last_username}
                                    </span>
                                  )}
                                </div>
                                <div class="flex items-center gap-2 shrink-0 text-[10px]">
                                  <button
                                    type="button"
                                    onClick={() => openEditPtSiteForm(site)}
                                    class="underline cursor-pointer"
                                    style={{ color: 'var(--accent)' }}
                                  >
                                    编辑
                                  </button>
                                  <button
                                    type="button"
                                    disabled={busyKey === `pt_sites:test:${site.id}`}
                                    onClick={() => void onTestPtSite(site.id)}
                                    class="underline cursor-pointer disabled:opacity-50"
                                    style={{ color: 'var(--text-secondary)' }}
                                  >
                                    {busyKey === `pt_sites:test:${site.id}` ? '测试中...' : '测试'}
                                  </button>
                                  <button
                                    type="button"
                                    disabled={busyKey === `pt_sites:del:${site.id}`}
                                    onClick={() => void onDeletePtSite(site.id)}
                                    class="underline cursor-pointer disabled:opacity-50"
                                    style={{ color: 'var(--danger)' }}
                                  >
                                    删除
                                  </button>
                                </div>
                              </div>
                              <div
                                class="text-[10px] font-mono truncate"
                                style={{ color: 'var(--text-muted)' }}
                              >
                                {site.id} · {site.origin}
                                {site.proxy_node_name
                                  ? ` · 代理: ${site.proxy_node_name}${
                                      site.proxy_node_latency_ms !== null
                                        ? ` (${site.proxy_node_latency_ms} ms)`
                                        : ''
                                    }`
                                  : site.proxy_url
                                    ? ' · 自定义代理'
                                    : ''}
                              </div>
                              {site.last_error && (
                                <div
                                  class="text-[10px] break-all"
                                  style={{ color: 'var(--warn)' }}
                                >
                                  {site.last_error}
                                </div>
                              )}
                            </div>
                          ))}
                        </div>
                      )}

                      {isPtSites && showPtSiteForm && (
                        <form
                          onSubmit={onSavePtSite}
                          class="p-3 rounded-xl border space-y-2.5"
                          style={{
                            background: 'var(--bg-app)',
                            borderColor: 'var(--accent)',
                          }}
                        >
                          <div class="flex items-center justify-between gap-2">
                            <span
                              class="font-medium text-[11px]"
                              style={{ color: 'var(--text-primary)' }}
                            >
                              {ptEditingId
                                ? `编辑 PT 站点：${ptEditingId}`
                                : `添加 PT 站点（${ptProfile === 'unit3d' ? 'API Token' : 'Cookie'} 加密存入 vault.bin）`}
                            </span>
                          </div>

                          <div class="grid grid-cols-1 sm:grid-cols-3 gap-2">
                            <div class="space-y-1">
                              <label class="text-[10px]" style={{ color: 'var(--text-secondary)' }}>
                                站点 ID（小写字母/数字）
                              </label>
                              <input
                                type="text"
                                required
                                disabled={Boolean(ptEditingId)}
                                value={ptSiteId}
                                onInput={(e) => setPtSiteId((e.target as HTMLInputElement).value)}
                                placeholder="pthome"
                                class="w-full px-2.5 py-1.5 rounded-lg border outline-none text-[11px] font-mono disabled:opacity-60"
                                style={{
                                  background: 'var(--bg-input)',
                                  borderColor: 'var(--border-strong)',
                                  color: 'var(--text-primary)',
                                }}
                              />
                            </div>
                            <div class="space-y-1">
                              <label class="text-[10px]" style={{ color: 'var(--text-secondary)' }}>
                                站点适配 Profile
                              </label>
                              <select
                                value={ptProfile}
                                onChange={(e) => setPtProfile((e.target as HTMLSelectElement).value)}
                                class="w-full px-2 py-1.5 rounded-lg border outline-none text-[11px]"
                                style={{
                                  background: 'var(--bg-input)',
                                  borderColor: 'var(--border-strong)',
                                  color: 'var(--text-primary)',
                                }}
                              >
                                <option value="pthome">PTHome (NexusPHP)</option>
                                <option value="novahd">NovaHD (NexusPHP)</option>
                                <option value="52pt">52PT (NexusPHP)</option>
                                <option value="nexusphp">通用 NexusPHP (Cookie)</option>
                                <option value="unit3d">UNIT3D (API Token，如 DarkPeers)</option>
                                <option value="tbdev">TBDev (Cookie，如 RetroToon)</option>
                              </select>
                            </div>
                            <div class="space-y-1">
                              <label class="text-[10px]" style={{ color: 'var(--text-secondary)' }}>
                                显示名称（可选）
                              </label>
                              <input
                                type="text"
                                value={ptSiteName}
                                onInput={(e) => setPtSiteName((e.target as HTMLInputElement).value)}
                                placeholder="PTHome"
                                class="w-full px-2.5 py-1.5 rounded-lg border outline-none text-[11px]"
                                style={{
                                  background: 'var(--bg-input)',
                                  borderColor: 'var(--border-strong)',
                                  color: 'var(--text-primary)',
                                }}
                              />
                            </div>
                          </div>

                          <div class="grid grid-cols-1 sm:grid-cols-3 gap-2">
                            <div class="sm:col-span-2 space-y-1">
                              <label class="text-[10px]" style={{ color: 'var(--text-secondary)' }}>
                                站点 Origin（必须 https://）
                              </label>
                              <input
                                type="url"
                                required
                                value={ptOrigin}
                                onInput={(e) => setPtOrigin((e.target as HTMLInputElement).value)}
                                placeholder={
                                  ptProfile === 'unit3d'
                                    ? 'https://darkpeers.org'
                                    : ptProfile === 'tbdev'
                                      ? 'https://retrotoon.world'
                                      : 'https://pthome.net'
                                }
                                class="w-full px-2.5 py-1.5 rounded-lg border outline-none text-[11px] font-mono"
                                style={{
                                  background: 'var(--bg-input)',
                                  borderColor: 'var(--border-strong)',
                                  color: 'var(--text-primary)',
                                }}
                              />
                            </div>
                            <div class="space-y-1">
                              <label class="text-[10px]" style={{ color: 'var(--text-secondary)' }}>
                                预期账号 ID（可选防串号）
                              </label>
                              <input
                                type="text"
                                value={ptExpectedUid}
                                onInput={(e) =>
                                  setPtExpectedUid((e.target as HTMLInputElement).value)
                                }
                                placeholder="12345"
                                class="w-full px-2.5 py-1.5 rounded-lg border outline-none text-[11px] font-mono"
                                style={{
                                  background: 'var(--bg-input)',
                                  borderColor: 'var(--border-strong)',
                                  color: 'var(--text-primary)',
                                }}
                              />
                            </div>
                          </div>

                          <div class="space-y-1.5">
                            <div class="flex items-center justify-between gap-2">
                              <label class="text-[10px]" style={{ color: 'var(--text-secondary)' }}>
                                代理模式（Cloudflare 站点可从 Clash 订阅选择节点）
                              </label>
                              {(ptSitesConfig?.subscription?.nodes.length ?? 0) > 0 && (
                                <button
                                  type="button"
                                  disabled={busyKey === 'pt_sub:test'}
                                  onClick={() => void onTestPtSubscription()}
                                  class="text-[10px] underline cursor-pointer disabled:opacity-50"
                                  style={{ color: 'var(--accent)' }}
                                >
                                  {busyKey === 'pt_sub:test' ? '测速中...' : '刷新节点延时'}
                                </button>
                              )}
                            </div>
                            <select
                              value={
                                ptProxyMode === 'node'
                                  ? `node:${ptProxyNodeId}`
                                  : ptProxyMode === 'custom'
                                    ? '__custom__'
                                    : '__direct__'
                              }
                              onChange={(e) => {
                                const val = (e.target as HTMLSelectElement).value;
                                if (val === '__direct__') {
                                  setPtProxyMode('direct');
                                  setPtProxyNodeId('');
                                } else if (val === '__custom__') {
                                  setPtProxyMode('custom');
                                  setPtProxyNodeId('');
                                } else if (val.startsWith('node:')) {
                                  setPtProxyMode('node');
                                  setPtProxyNodeId(val.slice(5));
                                }
                              }}
                              class="w-full px-2.5 py-1.5 rounded-lg border outline-none text-[11px]"
                              style={{
                                background: 'var(--bg-input)',
                                borderColor: 'var(--border-strong)',
                                color: 'var(--text-primary)',
                              }}
                            >
                              <option value="__direct__">直连（不使用代理）</option>
                              {(ptSitesConfig?.subscription?.nodes ?? []).map((node) => (
                                <option key={node.id} value={`node:${node.id}`}>
                                  {node.name} · {node.scheme.toUpperCase()} ·{' '}
                                  {node.latency_ms !== null
                                    ? `${node.latency_ms} ms`
                                    : node.last_tested_at
                                      ? '不可用/超时'
                                      : '未测速'}
                                </option>
                              ))}
                              <option value="__custom__">手动填写自定义代理地址...</option>
                            </select>
                            {ptProxyMode === 'custom' && (
                              <input
                                type="text"
                                value={ptProxyUrl}
                                onInput={(e) => setPtProxyUrl((e.target as HTMLInputElement).value)}
                                placeholder="https://user:pass@host:443 或 socks5h://127.0.0.1:7897"
                                class="w-full px-2.5 py-1.5 rounded-lg border outline-none text-[11px] font-mono"
                                style={{
                                  background: 'var(--bg-input)',
                                  borderColor: 'var(--border-strong)',
                                  color: 'var(--text-primary)',
                                }}
                              />
                            )}
                          </div>

                          <div class="space-y-1">
                            <label class="text-[10px]" style={{ color: 'var(--text-secondary)' }}>
                              {ptProfile === 'unit3d'
                                ? '站点 API Token（在站点个人设置中生成，不会回传给前端或模型）'
                                : '站点 Cookie（不会回传给前端或模型）'}
                            </label>
                            <textarea
                              rows={2}
                              spellcheck={false}
                              value={ptCookie}
                              onInput={(e) => setPtCookie((e.target as HTMLTextAreaElement).value)}
                              placeholder={
                                ptEditingId
                                  ? ptProfile === 'unit3d'
                                    ? '留空保持已加密保存的 API Token'
                                    : '留空保持已加密保存的 Cookie'
                                  : ptProfile === 'unit3d'
                                    ? '粘贴 UNIT3D 站点的 API Key / Bearer Token'
                                    : 'c_secure_uid=...; c_secure_pass=...; c_secure_ssl=...'
                              }
                              class="w-full px-2.5 py-1.5 rounded-lg border outline-none text-[11px] font-mono resize-none"
                              style={{
                                background: 'var(--bg-input)',
                                borderColor: 'var(--border-strong)',
                                color: 'var(--text-primary)',
                              }}
                            />
                          </div>

                          <div class="flex items-center gap-4 text-[11px]">
                            <label class="inline-flex items-center gap-1.5 cursor-pointer">
                              <input
                                type="checkbox"
                                checked={ptAllowExport}
                                onChange={(e) =>
                                  setPtAllowExport((e.target as HTMLInputElement).checked)
                                }
                              />
                              <span style={{ color: 'var(--text-secondary)' }}>
                                允许拉取并解析种子元数据（只读，不自动下载）
                              </span>
                            </label>
                            <label class="inline-flex items-center gap-1.5 cursor-pointer">
                              <input
                                type="checkbox"
                                checked={ptEnabled}
                                onChange={(e) =>
                                  setPtEnabled((e.target as HTMLInputElement).checked)
                                }
                              />
                              <span style={{ color: 'var(--text-secondary)' }}>启用此站点</span>
                            </label>
                          </div>

                          <div class="flex items-center justify-end gap-2 pt-0.5">
                            <button
                              type="button"
                              onClick={() => setShowPtSiteForm(false)}
                              class="px-2.5 py-1 rounded-lg border text-[11px] cursor-pointer"
                              style={{
                                borderColor: 'var(--border-subtle)',
                                color: 'var(--text-secondary)',
                              }}
                            >
                              取消
                            </button>
                            <button
                              type="submit"
                              disabled={busyKey === 'pt_sites:save'}
                              class="px-3 py-1 rounded-lg text-[11px] font-medium cursor-pointer disabled:opacity-50"
                              style={{ background: 'var(--accent)', color: '#fff' }}
                            >
                              {busyKey === 'pt_sites:save' ? '校验保存中...' : '保存并校验'}
                            </button>
                          </div>
                        </form>
                      )}

                      {expanded && (
                        <div
                          class="p-2.5 rounded-xl border space-y-1.5"
                          style={{
                            background: 'var(--bg-app)',
                            borderColor: 'var(--border-subtle)',
                          }}
                        >
                          {srv.tools.map((t) => (
                            <div key={t.name} class="flex items-start justify-between gap-2 text-[11px]">
                              <div class="min-w-0">
                                <code class="font-mono text-[10px]" style={{ color: 'var(--accent)' }}>
                                  {t.name}
                                </code>
                                <div class="text-[10px]" style={{ color: 'var(--text-secondary)' }}>
                                  {t.description}
                                </div>
                              </div>
                            </div>
                          ))}
                        </div>
                      )}

                      {editing && (
                        <BotAccessEditor
                          allBots={visibleBots}
                          selectedIds={srv.enabled_bot_ids}
                          busy={busyKey === accessKey}
                          onSave={(ids) => void onSaveBuiltinBots(srv, ids)}
                          onCancel={() => setEditingAccessKey(null)}
                        />
                      )}
                    </div>
                  );
                })}

                {/* Custom MCP Servers */}
                {filteredCustomMcp.map((srv) => {
                  const accessKey = `mcp:${srv.id}`;
                  const expanded = expandedServiceId === accessKey;
                  const editing = editingAccessKey === accessKey;
                  const connected = srv.status === 'connected';
                  return (
                    <div
                      key={srv.id}
                      class="p-3.5 rounded-2xl border flex flex-col gap-2"
                      style={{
                        background: 'var(--bg-card)',
                        borderColor: connected ? 'var(--border-subtle)' : 'var(--warn)',
                      }}
                    >
                      <div class="flex items-start justify-between gap-2">
                        <div class="flex items-start gap-2.5 min-w-0">
                          <McpServiceBadgeIcon serviceId="custom" size={38} />
                          <div class="min-w-0">
                            <div class="flex items-center gap-1.5 flex-wrap">
                              <span class="font-semibold text-xs truncate">{srv.name}</span>
                              {connected && (
                                <span style={{ color: 'var(--accent)' }} title="已连接">
                                  <UiIcon name="check" size={12} />
                                </span>
                              )}
                              {renderBotEmojiStack(srv.allowed_bot_ids)}
                            </div>
                            <div
                              class="text-[10px] font-mono truncate mt-0.5"
                              style={{ color: 'var(--text-muted)' }}
                              title={srv.endpoint_url}
                            >
                              {srv.endpoint_url}
                            </div>
                            {srv.description && (
                              <p
                                class="text-[11px] mt-0.5 line-clamp-1"
                                style={{ color: 'var(--text-secondary)' }}
                              >
                                {srv.description}
                              </p>
                            )}
                          </div>
                        </div>

                        <button
                          type="button"
                          onClick={() => setExpandedServiceId(expanded ? null : accessKey)}
                          class="inline-flex items-center gap-1 px-2 py-1 rounded-lg border text-[10px] shrink-0 cursor-pointer"
                          style={{
                            background: 'var(--bg-app)',
                            borderColor: 'var(--border-subtle)',
                            color: 'var(--text-secondary)',
                          }}
                        >
                          <span>{srv.tools.length} 个工具</span>
                          <UiIcon name={expanded ? 'chevronUp' : 'chevronDown'} size={11} />
                        </button>
                      </div>

                      {srv.last_error && (
                        <div
                          class="px-2.5 py-1.5 rounded-lg text-[10px] break-all"
                          style={{ background: 'var(--warn-soft)', color: 'var(--warn)' }}
                        >
                          {srv.last_error}
                        </div>
                      )}

                      <div class="flex items-center justify-between gap-2 text-[11px]">
                        <div class="truncate" style={{ color: 'var(--text-muted)' }}>
                          使用：{renderBotNamesSummary(srv.allowed_bot_ids)}
                        </div>
                        <button
                          type="button"
                          onClick={() => setEditingAccessKey(editing ? null : accessKey)}
                          class="underline cursor-pointer shrink-0"
                          style={{ color: 'var(--accent)' }}
                        >
                          {editing ? '收起' : '更改'}
                        </button>
                      </div>

                      <div
                        class="flex items-center justify-between text-[10px] pt-1 border-t"
                        style={{ borderColor: 'var(--border-subtle)' }}
                      >
                        <span
                          class="inline-flex items-center gap-1"
                          style={{ color: connected ? 'var(--accent)' : 'var(--warn)' }}
                        >
                          <UiIcon name={connected ? 'check' : 'warning'} size={11} />
                          <span>{connected ? 'MCP · active' : '未连接'}</span>
                        </span>
                        <div class="flex items-center gap-2.5" style={{ color: 'var(--text-secondary)' }}>
                          <button
                            type="button"
                            disabled={busyKey === `mcp:sync:${srv.id}`}
                            onClick={() => void onSyncMcp(srv)}
                            class="hover:underline cursor-pointer disabled:opacity-40"
                          >
                            {busyKey === `mcp:sync:${srv.id}` ? '探测中...' : '重新探测'}
                          </button>
                          <button
                            type="button"
                            onClick={() => openEditMcpForm(srv)}
                            class="hover:underline cursor-pointer"
                          >
                            编辑
                          </button>
                          <button
                            type="button"
                            disabled={busyKey === `mcp:del:${srv.id}`}
                            onClick={() => void onDeleteMcp(srv)}
                            class="hover:underline cursor-pointer"
                            style={{ color: 'var(--danger)' }}
                          >
                            移除
                          </button>
                        </div>
                      </div>

                      {expanded && (
                        <div
                          class="p-2.5 rounded-xl border space-y-1.5 max-h-40 overflow-y-auto"
                          style={{
                            background: 'var(--bg-app)',
                            borderColor: 'var(--border-subtle)',
                          }}
                        >
                          {srv.tools.length === 0 ? (
                            <div class="text-[10px]" style={{ color: 'var(--text-muted)' }}>
                              暂无已发现工具，点击「重新探测」刷新。
                            </div>
                          ) : (
                            srv.tools.map((t) => (
                              <div key={t.name} class="text-[11px]">
                                <code class="font-mono text-[10px]" style={{ color: 'var(--accent)' }}>
                                  {t.name}
                                </code>
                                {t.description && (
                                  <div class="text-[10px]" style={{ color: 'var(--text-secondary)' }}>
                                    {t.description}
                                  </div>
                                )}
                              </div>
                            ))
                          )}
                        </div>
                      )}

                      {editing && (
                        <BotAccessEditor
                          allBots={visibleBots}
                          selectedIds={srv.allowed_bot_ids}
                          busy={busyKey === `mcp:bots:${srv.id}`}
                          onSave={(ids) => void onSaveMcpBots(srv, ids)}
                          onCancel={() => setEditingAccessKey(null)}
                        />
                      )}
                    </div>
                  );
                })}
              </div>
            </section>
          )}

          {/* SECTION 3: Composio Cloud Apps */}
          {(tab === 'all' || tab === 'composio') && (
            <section class="space-y-3">
              <div class="flex flex-wrap items-center justify-between gap-2">
                <div>
                  <h3 class="text-[13px] font-semibold flex items-center gap-1.5">
                    <span>Composio 云端应用集成</span>
                    {composioConfig?.configured && (
                      <span
                        class="px-1.5 py-0 rounded-full text-[10px] font-normal"
                        style={{ background: 'var(--accent-soft)', color: 'var(--accent)' }}
                      >
                        已配置
                      </span>
                    )}
                  </h3>
                  <p class="text-[11px]" style={{ color: 'var(--text-muted)' }}>
                    通过 Composio 统一托管 OAuth 授权，连接一次即可将 Gmail、GitHub、Notion、Google Drive 等能力分配给任意机器人
                  </p>
                </div>
                <div class="flex items-center gap-2">
                  {composioConfig?.configured && (
                    <button
                      type="button"
                      disabled={busyKey === 'composio:sync'}
                      onClick={() => void onSyncComposio()}
                      class="inline-flex items-center gap-1.5 px-2.5 py-1 rounded-lg border text-[11px] cursor-pointer disabled:opacity-40"
                      style={{
                        background: 'var(--bg-card)',
                        borderColor: 'var(--border-subtle)',
                        color: 'var(--text-primary)',
                      }}
                    >
                      <UiIcon name="refresh" size={11} />
                      <span>{busyKey === 'composio:sync' ? '同步中...' : '同步账户'}</span>
                    </button>
                  )}
                  <button
                    type="button"
                    onClick={() => setShowComposioKeyForm((v) => !v)}
                    class="text-[11px] underline cursor-pointer"
                    style={{ color: 'var(--accent)' }}
                  >
                    {composioConfig?.configured ? '修改 Composio 密钥' : '添加 Composio 密钥'}
                  </button>
                </div>
              </div>

              {tab === 'composio' && (
                <div class="flex flex-wrap gap-1.5">
                  {composioCategories.map((cat) => (
                    <button
                      key={cat}
                      type="button"
                      onClick={() => setComposioCategory(cat)}
                      class="px-2.5 py-0.5 rounded-full text-[10px] cursor-pointer border"
                      style={{
                        background: composioCategory === cat ? 'var(--accent-soft)' : 'transparent',
                        borderColor:
                          composioCategory === cat ? 'var(--accent)' : 'var(--border-subtle)',
                        color: composioCategory === cat ? 'var(--accent)' : 'var(--text-secondary)',
                      }}
                    >
                      {cat}
                    </button>
                  ))}
                </div>
              )}

              {/* Connected Composio Apps */}
              {connectedComposio.length > 0 && (
                <div class="space-y-2">
                  <div class="text-[11px] font-medium" style={{ color: 'var(--text-secondary)' }}>
                    已连接 ({connectedComposio.length})
                  </div>
                  <div class="grid grid-cols-1 md:grid-cols-2 gap-3">
                    {connectedComposio.map((app) => {
                      const accessKey = `comp:${app.toolkit_slug}`;
                      const editing = editingAccessKey === accessKey;
                      return (
                        <div
                          key={app.toolkit_slug}
                          class="p-3.5 rounded-2xl border flex flex-col gap-2"
                          style={{
                            background: 'var(--bg-card)',
                            borderColor: 'var(--border-subtle)',
                          }}
                        >
                          <div class="flex items-start justify-between gap-2">
                            <div class="flex items-start gap-2.5 min-w-0">
                              <ComposioAppIcon slug={app.toolkit_slug} size={38} />
                              <div class="min-w-0">
                                <div class="flex items-center gap-1.5 flex-wrap">
                                  <span class="font-semibold text-xs">{app.display_name}</span>
                                  <span style={{ color: 'var(--accent)' }}>
                                    <UiIcon name="check" size={12} />
                                  </span>
                                  {renderBotEmojiStack(app.allowed_bot_ids)}
                                </div>
                                <p
                                  class="text-[11px] mt-0.5 line-clamp-1"
                                  style={{ color: 'var(--text-secondary)' }}
                                >
                                  {app.description}
                                </p>
                              </div>
                            </div>
                            <button
                              type="button"
                              disabled={busyKey === `composio:connect:${app.toolkit_slug}`}
                              onClick={() => void onConnectComposioApp(app)}
                              class="px-2.5 py-1 rounded-xl border text-[11px] shrink-0 cursor-pointer"
                              style={{
                                background: 'var(--bg-app)',
                                borderColor: 'var(--border-strong)',
                                color: 'var(--text-primary)',
                              }}
                            >
                              添加账户
                            </button>
                          </div>

                          <div class="flex items-center justify-between gap-2 text-[11px]">
                            <div class="truncate" style={{ color: 'var(--text-muted)' }}>
                              使用：{renderBotNamesSummary(app.allowed_bot_ids)}
                            </div>
                            <button
                              type="button"
                              onClick={() => setEditingAccessKey(editing ? null : accessKey)}
                              class="underline cursor-pointer shrink-0"
                              style={{ color: 'var(--accent)' }}
                            >
                              {editing ? '收起' : '更改'}
                            </button>
                          </div>

                          <div
                            class="flex items-center justify-between text-[10px] pt-1 border-t"
                            style={{ borderColor: 'var(--border-subtle)' }}
                          >
                            <span
                              class="inline-flex items-center gap-1"
                              style={{ color: 'var(--accent)' }}
                            >
                              <UiIcon name="check" size={11} />
                              <span>
                                {app.account_label || '个人'} · active
                                {app.tools.length > 0 ? ` · ${app.tools.length} 个工具` : ''}
                              </span>
                            </span>
                            <button
                              type="button"
                              disabled={busyKey === `composio:disc:${app.toolkit_slug}`}
                              onClick={() => void onDisconnectComposioApp(app)}
                              class="hover:underline cursor-pointer"
                              style={{ color: 'var(--text-secondary)' }}
                            >
                              {busyKey === `composio:disc:${app.toolkit_slug}`
                                ? '断开中...'
                                : '断开连接'}
                            </button>
                          </div>

                          {editing && (
                            <BotAccessEditor
                              allBots={visibleBots}
                              selectedIds={app.allowed_bot_ids}
                              busy={busyKey === `composio:bots:${app.toolkit_slug}`}
                              onSave={(ids) => void onSaveComposioBots(app, ids)}
                              onCancel={() => setEditingAccessKey(null)}
                            />
                          )}
                        </div>
                      );
                    })}
                  </div>
                </div>
              )}

              {/* Available / Recommended Composio Apps */}
              <div class="space-y-2">
                <div class="text-[11px] font-medium" style={{ color: 'var(--text-secondary)' }}>
                  为你推荐 · 可一键连接 ({availableComposio.length})
                </div>
                <div class="grid grid-cols-1 md:grid-cols-2 gap-3">
                  {availableComposio.map((app) => {
                    const connecting = busyKey === `composio:connect:${app.toolkit_slug}`;
                    return (
                      <div
                        key={app.toolkit_slug}
                        class="p-3.5 rounded-2xl border flex items-center justify-between gap-3"
                        style={{
                          background: 'var(--bg-card)',
                          borderColor: 'var(--border-subtle)',
                        }}
                      >
                        <div class="flex items-center gap-2.5 min-w-0">
                          <ComposioAppIcon slug={app.toolkit_slug} size={38} />
                          <div class="min-w-0">
                            <div class="flex items-center gap-1.5">
                              <span class="font-semibold text-xs truncate">{app.display_name}</span>
                              <span
                                class="px-1.5 py-0 rounded text-[10px]"
                                style={{
                                  background: 'var(--bg-app)',
                                  color: 'var(--text-muted)',
                                }}
                              >
                                {app.category}
                              </span>
                            </div>
                            <p
                              class="text-[11px] mt-0.5 line-clamp-1"
                              style={{ color: 'var(--text-secondary)' }}
                            >
                              {app.description}
                            </p>
                            {app.toolkit_slug === 'telegram' && (
                              <button
                                type="button"
                                onClick={() => {
                                  showAppCenter.value = false;
                                  openSettings('messaging');
                                }}
                                class="mt-1 text-[10px] hover:underline cursor-pointer"
                                style={{ color: '#38bdf8' }}
                              >
                                推荐：使用原生 Bot Token 通道直接双向聊天 →
                              </button>
                            )}
                          </div>
                        </div>
                        <button
                          type="button"
                          disabled={connecting}
                          onClick={() => void onConnectComposioApp(app)}
                          class="px-3 py-1.5 rounded-xl border text-[11px] font-medium shrink-0 cursor-pointer transition disabled:opacity-50"
                          style={{
                            background: 'var(--bg-app)',
                            borderColor: 'var(--border-strong)',
                            color: 'var(--text-primary)',
                          }}
                        >
                          {connecting ? '授权中...' : '连接'}
                        </button>
                      </div>
                    );
                  })}
                </div>
              </div>

              {/* Official Composio Live Directory Search (`GET /api/v3/toolkits`) */}
              <div
                class="p-3.5 rounded-2xl border space-y-3"
                style={{
                  background: 'var(--bg-card)',
                  borderColor: 'var(--border-subtle)',
                }}
              >
                <div class="flex flex-wrap items-center justify-between gap-2">
                  <div>
                    <div class="text-xs font-semibold">探索 Composio 官方全量应用目录</div>
                    <div class="text-[11px]" style={{ color: 'var(--text-secondary)' }}>
                      实时查询 Composio v3 支持的数百款应用，并自动识别认证方式（一键 OAuth / 密钥 / 免认证）
                    </div>
                  </div>
                </div>

                <form
                  onSubmit={(e) => {
                    e.preventDefault();
                    void onSearchComposioDirectory(false);
                  }}
                  class="flex items-center gap-2"
                >
                  <input
                    type="text"
                    value={dirQuery}
                    onInput={(e) => setDirQuery((e.target as HTMLInputElement).value)}
                    placeholder="搜索 Composio 应用（如 youtube、airtable、trello、figma、留空按热门列出）"
                    class="flex-1 min-w-0 px-3 py-1.5 rounded-xl border text-xs outline-none"
                    style={{
                      background: 'var(--bg-input)',
                      borderColor: 'var(--border-strong)',
                      color: 'var(--text-primary)',
                    }}
                  />
                  <button
                    type="submit"
                    disabled={dirLoading}
                    class="px-3.5 py-1.5 rounded-xl text-xs font-medium shrink-0 cursor-pointer disabled:opacity-50"
                    style={{ background: 'var(--accent)', color: 'var(--accent-contrast)' }}
                  >
                    {dirLoading ? '查询中...' : dirLoaded ? '搜索' : '拉取目录'}
                  </button>
                </form>

                {dirLoaded && (
                  <div class="space-y-2.5">
                    {dirItems.length === 0 ? (
                      <div class="text-[11px] py-2" style={{ color: 'var(--text-muted)' }}>
                        未找到匹配的 Composio 应用，可尝试其他英文关键词。
                      </div>
                    ) : (
                      <div class="grid grid-cols-1 md:grid-cols-2 gap-2.5">
                        {dirItems.map((item) => {
                          const connecting = busyKey === `composio:connect:${item.slug}`;
                          const modeLabel =
                            item.auth_mode === 'managed_oauth'
                              ? '一键 OAuth'
                              : item.auth_mode === 'custom_token'
                                ? '密钥/Token'
                                : item.auth_mode === 'no_auth'
                                  ? '免认证'
                                  : '自备 OAuth';
                          return (
                            <div
                              key={item.slug}
                              class="p-3 rounded-xl border flex items-center justify-between gap-2.5"
                              style={{
                                background: 'var(--bg-app)',
                                borderColor: 'var(--border-subtle)',
                              }}
                            >
                              <div class="flex items-center gap-2.5 min-w-0">
                                {item.logo ? (
                                  <img
                                    src={item.logo}
                                    alt={item.name}
                                    class="w-8 h-8 rounded-lg object-contain shrink-0 p-1"
                                    style={{ background: 'var(--bg-card)' }}
                                  />
                                ) : (
                                  <ComposioAppIcon slug={item.slug} size={32} />
                                )}
                                <div class="min-w-0">
                                  <div class="flex items-center gap-1.5 flex-wrap">
                                    <span class="font-medium text-xs truncate">{item.name}</span>
                                    <span
                                      class="px-1.5 py-0 rounded text-[10px]"
                                      style={{
                                        background:
                                          item.auth_mode === 'managed_oauth'
                                            ? 'var(--accent-soft)'
                                            : 'var(--bg-card)',
                                        color:
                                          item.auth_mode === 'managed_oauth'
                                            ? 'var(--accent)'
                                            : 'var(--text-secondary)',
                                      }}
                                    >
                                      {modeLabel}
                                    </span>
                                  </div>
                                  <div
                                    class="text-[10.5px] mt-0.5 line-clamp-1"
                                    style={{ color: 'var(--text-secondary)' }}
                                  >
                                    {item.description || item.slug}
                                  </div>
                                </div>
                              </div>
                              {item.connected ? (
                                <span
                                  class="text-[11px] font-medium shrink-0 px-2"
                                  style={{ color: 'var(--accent)' }}
                                >
                                  已连接 ✓
                                </span>
                              ) : item.no_auth ? (
                                <span
                                  class="text-[10.5px] shrink-0 px-2"
                                  style={{ color: 'var(--text-muted)' }}
                                >
                                  无需授权
                                </span>
                              ) : (
                                <button
                                  type="button"
                                  disabled={connecting}
                                  onClick={() =>
                                    void onConnectComposioApp({
                                      toolkit_slug: item.slug,
                                      display_name: item.name,
                                    })
                                  }
                                  class="px-2.5 py-1 rounded-lg border text-[11px] shrink-0 cursor-pointer disabled:opacity-50"
                                  style={{
                                    background: 'var(--bg-card)',
                                    borderColor: 'var(--border-strong)',
                                    color: 'var(--text-primary)',
                                  }}
                                >
                                  {connecting ? '授权中...' : '连接'}
                                </button>
                              )}
                            </div>
                          );
                        })}
                      </div>
                    )}

                    {dirCursor && (
                      <div class="flex justify-center pt-1">
                        <button
                          type="button"
                          disabled={dirLoading}
                          onClick={() => void onSearchComposioDirectory(true)}
                          class="px-3.5 py-1 rounded-full border text-[11px] cursor-pointer disabled:opacity-50"
                          style={{
                            borderColor: 'var(--border-strong)',
                            color: 'var(--text-secondary)',
                          }}
                        >
                          {dirLoading ? '加载中...' : '加载更多应用'}
                        </button>
                      </div>
                    )}
                  </div>
                )}
              </div>
            </section>
          )}
        </div>
      </div>
    </div>
  );
}
