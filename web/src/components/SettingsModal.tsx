import { useEffect, useState } from 'preact/hooks';
import { api } from '../api/client';
import {
  allowedRoots,
  applyTheme,
  bots,
  loadBootstrap,
  providers,
  settingsTab,
  showSettings,
  showToast,
  telegramChannel,
  theme,
  updateStatus,
  usageStatus,
  watchForRestart,
} from '../state/store';
import type { NasOverview, ProviderKind, UpdateStage } from '../types';
import { TelegramMessagingPanel } from './TelegramMessagingPanel';
import { UsageBudgetPanel } from './UsageBudgetPanel';

type Tab = 'providers' | 'usage' | 'messaging' | 'roots' | 'nas' | 'update' | 'appearance' | 'audit';

function formatBytes(bytes: number): string {
  if (!bytes || bytes <= 0) return '0 B';
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(2)} MB`;
}

function formatDateTime(iso?: string | null): string {
  if (!iso) return '';
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return iso;
  return d.toLocaleString('zh-CN');
}

function formatSpeed(bps?: number): string {
  if (!bps || bps <= 0) return '';
  return `${formatBytes(bps)}/s`;
}

function stageLabel(stage: UpdateStage): string {
  switch (stage) {
    case 'checking':
      return '正在检查可用更新...';
    case 'downloading':
      return '正在下载 QPKG 安装包...';
    case 'verifying':
      return '正在验证 SHA-256 与 QNAPQPKG 签名...';
    case 'installing':
      return '正在启动 QPKG 原地升级脚本...';
    case 'restarting':
      return '正在升级并重启服务（等待恢复）...';
    case 'downloaded':
      return '安装包已下载并校验通过';
    case 'failed':
      return '上次更新操作失败';
    default:
      return '空闲';
  }
}

export function SettingsModal() {
  const [tab, setTab] = useState<Tab>('providers');
  const [editingProviderId, setEditingProviderId] = useState<string | null>(null);
  const [confirmDeleteProviderId, setConfirmDeleteProviderId] = useState<string | null>(null);
  const [provName, setProvName] = useState('');
  const [provKind, setProvKind] = useState<ProviderKind>('openai_compat');
  const [provBaseUrl, setProvBaseUrl] = useState('https://api.deepseek.com/v1');
  const [provModel, setProvModel] = useState('deepseek-chat');
  const [provKey, setProvKey] = useState('');
  const [provAvailableModels, setProvAvailableModels] = useState<string[]>([]);
  const [provSelectedModels, setProvSelectedModels] = useState<string[]>([]);
  const [provModelSearch, setProvModelSearch] = useState('');
  const [fetchingModels, setFetchingModels] = useState(false);
  const [fetchModelsHint, setFetchModelsHint] = useState<string | null>(null);
  const [probeMsg, setProbeMsg] = useState<Record<string, string>>({});

  const [newRoot, setNewRoot] = useState('');
  const [nas, setNas] = useState<NasOverview | null>(null);
  const [audit, setAudit] = useState<{ entries: any[]; chain_valid: boolean } | null>(null);

  // Updater form state
  const [updEnabled, setUpdEnabled] = useState(true);
  const [updAutoInstall, setUpdAutoInstall] = useState(false);
  const [updPrerelease, setUpdPrerelease] = useState(false);
  const [updRepo, setUpdRepo] = useState('lubezhang/qnap-agent');
  const [updInterval, setUpdInterval] = useState(360);
  const [updMirror, setUpdMirror] = useState('');
  const [updProxy, setUpdProxy] = useState('');
  const [updToken, setUpdToken] = useState('');
  const [updClearToken, setUpdClearToken] = useState(false);
  const [updBusy, setUpdBusy] = useState(false);
  const [manualFile, setManualFile] = useState<File | null>(null);
  const [manualSha, setManualSha] = useState('');
  const [uploadPct, setUploadPct] = useState<number | null>(null);
  const [dragActive, setDragActive] = useState(false);
  const [nowTick, setNowTick] = useState(() => Date.now());

  const open = showSettings.value;

  useEffect(() => {
    if (open) {
      setTab(settingsTab.value);
    } else {
      setEditingProviderId(null);
      setConfirmDeleteProviderId(null);
    }
  }, [open, settingsTab.value]);

  useEffect(() => {
    if (!open) return;
    function onKeyDown(e: KeyboardEvent) {
      if (e.key === 'Escape') showSettings.value = false;
    }
    document.addEventListener('keydown', onKeyDown);
    return () => document.removeEventListener('keydown', onKeyDown);
  }, [open]);

  useEffect(() => {
    if (!showSettings.value) return;
    if (tab === 'nas') {
      void api.nasOverview().then(setNas).catch(() => {});
    } else if (tab === 'audit') {
      void api.listAudit(50).then(setAudit).catch(() => {});
    } else if (tab === 'update') {
      void api
        .getUpdateStatus()
        .then((st) => {
          updateStatus.value = st;
          setUpdEnabled(st.config.enabled);
          setUpdAutoInstall(st.config.auto_install);
          setUpdPrerelease(st.config.include_prerelease);
          setUpdRepo(st.config.repo);
          setUpdInterval(st.config.check_interval_minutes ?? (st.config.check_interval_hours || 6) * 60);
          setUpdMirror(st.config.mirror_prefix || '');
          setUpdProxy(st.config.http_proxy || '');
          setUpdToken('');
          setUpdClearToken(false);
        })
        .catch(() => {});
    }
  }, [showSettings.value, tab]);

  const activeStage = updateStatus.value?.stage;
  const stageActive =
    activeStage === 'checking' ||
    activeStage === 'downloading' ||
    activeStage === 'verifying' ||
    activeStage === 'installing' ||
    activeStage === 'restarting';

  // Fallback polling while an update stage is active in case SSE reconnects or drops frames
  useEffect(() => {
    if (!showSettings.value || tab !== 'update' || !stageActive) return;
    const pollTimer = window.setInterval(() => {
      void api
        .getUpdateStatus()
        .then((st) => {
          const prevStage = updateStatus.value?.stage;
          updateStatus.value = st;
          if (st.stage === 'restarting' && prevStage !== 'restarting') {
            watchForRestart(st.current_version);
          } else if (st.stage === 'downloaded' && prevStage !== 'downloaded') {
            showToast('已完成下载与 SHA-256 校验（非 QTS 宿主机，请手动在 App Center 安装）');
          } else if (st.stage === 'failed' && prevStage !== 'failed' && st.error) {
            showToast(st.error, 'error');
          }
        })
        .catch(() => {});
    }, 1500);
    const clockTimer = window.setInterval(() => setNowTick(Date.now()), 1000);
    return () => {
      window.clearInterval(pollTimer);
      window.clearInterval(clockTimer);
    };
  }, [showSettings.value, tab, stageActive]);

  if (!showSettings.value) return null;

  function startEditProvider(p: (typeof providers.value)[number]) {
    setEditingProviderId(p.id);
    setConfirmDeleteProviderId(null);
    setProvName(p.name);
    setProvKind(p.kind);
    setProvBaseUrl(p.base_url);
    setProvModel(p.default_model);
    setProvKey('');
    const initialModels = Array.from(
      new Set([p.default_model, ...(p.models || [])].filter((m) => Boolean(m && m.trim()))),
    );
    setProvAvailableModels(initialModels);
    setProvSelectedModels(initialModels);
    setProvModelSearch('');
    setFetchModelsHint(null);
  }

  function cancelEditProvider() {
    setEditingProviderId(null);
    setProvName('');
    setProvKind('openai_compat');
    setProvBaseUrl('https://api.deepseek.com/v1');
    setProvModel('deepseek-chat');
    setProvKey('');
    setProvAvailableModels([]);
    setProvSelectedModels([]);
    setProvModelSearch('');
    setFetchModelsHint(null);
  }

  function toggleProvModel(modelId: string) {
    const trimmed = modelId.trim();
    if (!trimmed) return;
    if (trimmed === provModel.trim()) {
      showToast('默认模型始终在 Bot 可用列表中；如需取消勾选请先切换其他默认模型', 'warn');
      return;
    }
    setProvSelectedModels((prev) =>
      prev.includes(trimmed) ? prev.filter((m) => m !== trimmed) : [...prev, trimmed],
    );
  }

  function setDefaultProvModel(modelId: string) {
    const trimmed = modelId.trim();
    if (!trimmed) return;
    setProvModel(trimmed);
    setProvSelectedModels((prev) => (prev.includes(trimmed) ? prev : [trimmed, ...prev]));
  }

  async function onFetchProviderModels() {
    const url = provBaseUrl.trim();
    if (!url) {
      showToast('请先填写 Base URL', 'warn');
      return;
    }
    setFetchingModels(true);
    setFetchModelsHint(null);
    try {
      const res = await api.fetchProviderModels({
        id: editingProviderId || undefined,
        kind: provKind,
        base_url: url,
        api_key: provKey.trim() || undefined,
      });
      if (!res.ok) {
        setFetchModelsHint(`获取失败：${res.message}`);
        showToast(res.message || '获取模型列表失败', 'error');
        return;
      }
      const remote = res.models || [];
      if (remote.length === 0) {
        setFetchModelsHint(`接口已连通（${res.latency_ms}ms），但未返回模型列表`);
        showToast('接口已连通，但未返回模型列表', 'warn');
        return;
      }
      const curDefault = provModel.trim();
      const mergedAvailable = Array.from(
        new Set([...(curDefault ? [curDefault] : []), ...provSelectedModels, ...remote]),
      );
      setProvAvailableModels(mergedAvailable);

      if (provSelectedModels.length === 0) {
        const fallbackDefault = curDefault || remote[0];
        if (!curDefault && fallbackDefault) setProvModel(fallbackDefault);
        setProvSelectedModels(fallbackDefault ? [fallbackDefault] : []);
      } else if (curDefault && !provSelectedModels.includes(curDefault)) {
        setProvSelectedModels([curDefault, ...provSelectedModels]);
      }

      setFetchModelsHint(`已获取 ${remote.length} 个模型（${res.latency_ms}ms），勾选可在 Bot 中使用的模型`);
      showToast(`已获取 ${remote.length} 个模型`);
    } catch (err: any) {
      const msg = err?.message || '获取模型列表失败';
      setFetchModelsHint(`获取失败：${msg}`);
      showToast(msg, 'error');
    } finally {
      setFetchingModels(false);
    }
  }

  async function onAddProvider(e: Event) {
    e.preventDefault();
    const editingExisting = editingProviderId
      ? providers.value.find((p) => p.id === editingProviderId)
      : null;
    const defaultModel = provModel.trim();
    const finalModels = Array.from(
      new Set([defaultModel, ...provSelectedModels].filter((m) => Boolean(m && m.trim()))),
    );
    try {
      await api.upsertProvider({
        id: editingProviderId || undefined,
        name: provName.trim(),
        kind: provKind,
        base_url: provBaseUrl.trim(),
        default_model: defaultModel,
        models: finalModels,
        api_key: provKey.trim() || undefined,
        enabled: editingExisting ? editingExisting.enabled : true,
      });
      const wasEditing = Boolean(editingProviderId);
      cancelEditProvider();
      showToast(
        wasEditing
          ? `服务商配置已更新（已启用 ${finalModels.length} 个 Bot 可用模型）`
          : '服务商已保存（API Key 已加密写入 vault.bin）',
      );
      await loadBootstrap();
    } catch (err: any) {
      showToast(err?.message || '保存服务商失败', 'error');
    }
  }

  async function onProbe(id: string) {
    setProbeMsg((p) => ({ ...p, [id]: '探测中...' }));
    try {
      const res = await api.probeProvider(id);
      setProbeMsg((p) => ({
        ...p,
        [id]: `${res.ok ? '✅' : '❌'} ${res.message} (${res.latency_ms}ms)`,
      }));
      if (res.ok) {
        await loadBootstrap();
      }
    } catch (err: any) {
      setProbeMsg((p) => ({ ...p, [id]: `❌ ${err?.message || '探测失败'}` }));
    }
  }

  async function onDeleteProvider(id: string) {
    try {
      await api.deleteProvider(id);
      setConfirmDeleteProviderId(null);
      if (editingProviderId === id) {
        cancelEditProvider();
      }
      showToast('已删除模型服务商');
      await loadBootstrap();
    } catch (err: any) {
      showToast(err?.message || '删除失败', 'error');
    }
  }

  async function onAddRoot(e: Event) {
    e.preventDefault();
    if (!newRoot.trim()) return;
    try {
      const next = [...allowedRoots.value, newRoot.trim()];
      await api.putRoots(next);
      setNewRoot('');
      showToast('共享目录白名单已更新');
      await loadBootstrap();
    } catch (err: any) {
      showToast(err?.message || '添加白名单目录失败', 'error');
    }
  }

  async function onRemoveRoot(root: string) {
    try {
      const next = allowedRoots.value.filter((r) => r !== root);
      await api.putRoots(next);
      await loadBootstrap();
    } catch (err: any) {
      showToast(err?.message || '移除失败', 'error');
    }
  }

  async function onToggleBotRoot(botId: string, root: string) {
    const bot = bots.value.find((b) => b.id === botId);
    if (!bot) return;
    const has = bot.allowed_roots.includes(root);
    const next = has
      ? bot.allowed_roots.filter((r) => r !== root)
      : [...bot.allowed_roots, root];
    try {
      await api.patchBot(botId, { allowed_roots: next });
      await loadBootstrap();
    } catch (err: any) {
      showToast(err?.message || '更新角色目录权限失败', 'error');
    }
  }

  async function onSwitchTheme(next: 'midnight' | 'daylight') {
    applyTheme(next);
    try {
      await api.putTheme(next);
    } catch {
      // ignore
    }
  }

  async function onLogout() {
    await api.logout();
    window.location.reload();
  }

  async function onCheckUpdate() {
    setUpdBusy(true);
    try {
      const st = await api.checkUpdate();
      updateStatus.value = st;
      if (st.update_available && st.latest) {
        showToast(`发现新版本 v${st.latest.version}`);
      } else {
        showToast(`当前 v${st.current_version} 已是最新版本`);
      }
    } catch (err: any) {
      showToast(err?.message || '检查更新失败', 'error');
    } finally {
      setUpdBusy(false);
    }
  }

  async function onInstallUpdate() {
    const st = updateStatus.value;
    if (!st?.latest) return;
    setUpdBusy(true);
    try {
      const next = await api.installUpdate(false, true);
      updateStatus.value = next;
      setNowTick(Date.now());
      if (next.stage === 'restarting') {
        showToast(`正在安装 v${st.latest.version} 并重启服务，请稍候...`);
        watchForRestart(next.current_version);
      } else if (next.stage === 'downloaded') {
        showToast('已完成下载与 SHA-256 校验（非 QTS 宿主机，请手动在 App Center 安装）');
      } else {
        showToast(`已开始后台下载 v${st.latest.version} 安装包`);
      }
    } catch (err: any) {
      showToast(err?.message || '触发更新失败', 'error');
    } finally {
      setUpdBusy(false);
    }
  }

  async function onCancelUpdate() {
    try {
      const next = await api.cancelUpdate();
      updateStatus.value = next;
      showToast('已取消当前更新下载');
    } catch (err: any) {
      showToast(err?.message || '取消下载失败', 'error');
    }
  }

  async function onUploadManualPackage(e: Event) {
    e.preventDefault();
    if (!manualFile) {
      showToast('请先选择本地 .qpkg 安装包', 'warn');
      return;
    }
    if (!manualFile.name.toLowerCase().endsWith('.qpkg')) {
      showToast('仅支持上传 .qpkg 格式的安装包', 'error');
      return;
    }
    setUpdBusy(true);
    setUploadPct(0);
    try {
      const next = await api.uploadUpdatePackage(
        manualFile,
        manualSha.trim() || undefined,
        (pct) => setUploadPct(pct),
      );
      updateStatus.value = next;
      setManualFile(null);
      setManualSha('');
      if (next.stage === 'restarting') {
        showToast('安装包校验通过，正在原地升级并重启服务，请稍候...');
        watchForRestart(next.current_version);
      } else if (next.stage === 'downloaded') {
        showToast('安装包已上传并校验通过（非 QTS 宿主机，未执行自动安装）');
      }
    } catch (err: any) {
      showToast(err?.message || '手工上传安装失败', 'error');
    } finally {
      setUpdBusy(false);
      setUploadPct(null);
    }
  }

  async function onSaveUpdateConfig(e: Event) {
    e.preventDefault();
    setUpdBusy(true);
    try {
      const next = await api.putUpdateConfig({
        enabled: updEnabled,
        auto_install: updAutoInstall,
        include_prerelease: updPrerelease,
        repo: updRepo.trim(),
        check_interval_minutes: Number(updInterval) || 360,
        mirror_prefix: updMirror.trim(),
        http_proxy: updProxy.trim(),
        github_token: updToken.trim() || undefined,
        clear_github_token: updClearToken,
      });
      updateStatus.value = next;
      setUpdToken('');
      setUpdClearToken(false);
      showToast('自动更新策略已保存');
    } catch (err: any) {
      showToast(err?.message || '保存更新配置失败', 'error');
    } finally {
      setUpdBusy(false);
    }
  }

  const upd = updateStatus.value;
  const updRunning =
    updBusy ||
    upd?.stage === 'checking' ||
    upd?.stage === 'downloading' ||
    upd?.stage === 'verifying' ||
    upd?.stage === 'installing' ||
    upd?.stage === 'restarting';

  return (
    <div
      class="fixed inset-0 z-50 flex items-center justify-center p-4 bg-black/55"
      onClick={() => (showSettings.value = false)}
    >
      <div
        class="w-full max-w-[820px] h-[min(640px,86vh)] flex flex-col rounded-2xl border shadow-2xl overflow-hidden"
        style={{ background: 'var(--bg-modal)', borderColor: 'var(--border-subtle)' }}
        onClick={(e) => e.stopPropagation()}
      >
        <div
          class="px-5 py-3.5 border-b flex items-center justify-between shrink-0"
          style={{ borderColor: 'var(--border-subtle)' }}
        >
          <h3 class="text-sm font-semibold">⚙️ 系统设置与 NAS 概览</h3>
          <button
            type="button"
            onClick={() => (showSettings.value = false)}
            class="px-2 py-1 text-xs cursor-pointer"
            style={{ color: 'var(--text-secondary)' }}
          >
            ✕
          </button>
        </div>

        <div class="flex-1 min-h-0 flex flex-col sm:flex-row overflow-hidden">
          <nav
            aria-label="设置分类"
            class="shrink-0 flex sm:flex-col gap-1 px-3 py-2.5 sm:py-3 sm:w-44 border-b sm:border-b-0 sm:border-r text-xs overflow-x-auto sm:overflow-x-visible sm:overflow-y-auto"
            style={{
              background: 'var(--bg-sidebar)',
              borderColor: 'var(--border-subtle)',
            }}
          >
            {(
              [
                ['providers', '模型服务商'],
                ['usage', '用量与预算'],
                ['messaging', '消息通道'],
                ['roots', '白名单目录'],
                ['nas', 'NAS 概览'],
                ['update', '版本更新'],
                ['appearance', '主题与账户'],
                ['audit', '安全审计链'],
              ] as Array<[Tab, string]>
            ).map(([k, label]) => {
              const active = tab === k;
              const usageLevel = usageStatus.value?.level;
              return (
                <button
                  key={k}
                  type="button"
                  onClick={() => setTab(k)}
                  class={`px-3 py-2 rounded-lg cursor-pointer shrink-0 sm:w-full text-left inline-flex items-center justify-between gap-2 transition-colors ${
                    active ? 'font-medium' : 'hover:bg-[var(--bg-hover)]'
                  }`}
                  style={{
                    background: active ? 'var(--accent-soft)' : undefined,
                    color: active ? 'var(--accent)' : 'var(--text-secondary)',
                  }}
                >
                  <span class="truncate">{label}</span>
                  {k === 'usage' && (usageLevel === 'blocked' || usageLevel === 'warning') && (
                    <span
                      class="inline-block w-1.5 h-1.5 rounded-full shrink-0"
                      style={{
                        background: usageLevel === 'blocked' ? '#ef4444' : 'var(--warn)',
                      }}
                    />
                  )}
                  {k === 'update' && upd?.update_available && (
                    <span
                      class="inline-block w-1.5 h-1.5 rounded-full shrink-0"
                      style={{ background: 'var(--warn)' }}
                    />
                  )}
                  {k === 'messaging' && telegramChannel.value?.linked && (
                    <span
                      class="inline-block w-1.5 h-1.5 rounded-full shrink-0"
                      style={{ background: 'var(--success)' }}
                    />
                  )}
                </button>
              );
            })}
          </nav>

          <div class="flex-1 min-w-0 min-h-0 overflow-y-auto p-5 text-xs space-y-4">
          {tab === 'usage' && <UsageBudgetPanel />}
          {tab === 'messaging' && <TelegramMessagingPanel />}

          {tab === 'providers' && (
            <>
              <form
                onSubmit={onAddProvider}
                class="p-3.5 rounded-xl border space-y-2.5"
                style={{
                  background: 'var(--bg-card)',
                  borderColor: editingProviderId ? 'var(--accent)' : 'var(--border-subtle)',
                }}
              >
                <div class="flex items-center justify-between gap-2">
                  <div class="font-medium">
                    {editingProviderId
                      ? `编辑模型服务商：${provName || editingProviderId}`
                      : '添加模型服务商（API Key 只写不回显）'}
                  </div>
                  {editingProviderId && (
                    <button
                      type="button"
                      onClick={cancelEditProvider}
                      class="text-[11px] cursor-pointer"
                      style={{ color: 'var(--text-secondary)' }}
                    >
                      取消编辑
                    </button>
                  )}
                </div>
                <div class="grid grid-cols-1 sm:grid-cols-2 gap-2">
                  <input
                    type="text"
                    required
                    value={provName}
                    onInput={(e) => setProvName((e.target as HTMLInputElement).value)}
                    placeholder="名称（如 DeepSeek / Claude / 本地 Ollama）"
                    class="px-2.5 py-1.5 rounded-lg border outline-none"
                    style={{ background: 'var(--bg-input)', borderColor: 'var(--border-strong)', color: 'var(--text-primary)' }}
                  />
                  <select
                    value={provKind}
                    onChange={(e) => setProvKind((e.target as HTMLSelectElement).value as ProviderKind)}
                    class="px-2.5 py-1.5 rounded-lg border"
                    style={{ background: 'var(--bg-input)', borderColor: 'var(--border-strong)', color: 'var(--text-primary)' }}
                  >
                    <option value="openai_compat">OpenAI-Compatible（DeepSeek/OpenAI/Ollama）</option>
                    <option value="anthropic">Anthropic 原生（支持前缀缓存）</option>
                  </select>
                  <input
                    type="url"
                    required
                    value={provBaseUrl}
                    onInput={(e) => setProvBaseUrl((e.target as HTMLInputElement).value)}
                    placeholder="Base URL（如 https://api.deepseek.com/v1）"
                    class="px-2.5 py-1.5 rounded-lg border outline-none"
                    style={{ background: 'var(--bg-input)', borderColor: 'var(--border-strong)', color: 'var(--text-primary)' }}
                  />
                  <div class="flex gap-1.5">
                    <input
                      type="text"
                      required
                      value={provModel}
                      onInput={(e) => setProvModel((e.target as HTMLInputElement).value)}
                      placeholder="默认模型（如 deepseek-chat）"
                      class="flex-1 min-w-0 px-2.5 py-1.5 rounded-lg border outline-none"
                      style={{ background: 'var(--bg-input)', borderColor: 'var(--border-strong)', color: 'var(--text-primary)' }}
                    />
                    <button
                      type="button"
                      disabled={fetchingModels}
                      onClick={() => void onFetchProviderModels()}
                      class="px-2.5 py-1.5 rounded-lg border text-[11px] font-medium shrink-0 cursor-pointer disabled:opacity-50 transition"
                      style={{
                        background: 'var(--bg-input)',
                        borderColor: 'var(--accent)',
                        color: 'var(--accent)',
                      }}
                      title="从服务商 API 拉取可用模型列表"
                    >
                      {fetchingModels ? '获取中...' : '获取模型'}
                    </button>
                  </div>
                </div>
                <div class="flex gap-2">
                  <input
                    type="password"
                    value={provKey}
                    onInput={(e) => setProvKey((e.target as HTMLInputElement).value)}
                    placeholder={
                      editingProviderId
                        ? '留空保留现有 API Key，输入新值可覆盖'
                        : 'API Key（可选；局域网 Ollama 可留空）'
                    }
                    class="flex-1 px-2.5 py-1.5 rounded-lg border outline-none"
                    style={{ background: 'var(--bg-input)', borderColor: 'var(--border-strong)', color: 'var(--text-primary)' }}
                  />
                  <button
                    type="submit"
                    class="px-4 py-1.5 rounded-lg font-medium cursor-pointer"
                    style={{ background: 'var(--accent)', color: 'var(--accent-contrast)' }}
                  >
                    {editingProviderId ? '保存修改' : '保存'}
                  </button>
                </div>

                {fetchModelsHint && (
                  <div class="text-[11px]" style={{ color: 'var(--text-secondary)' }}>
                    {fetchModelsHint}
                  </div>
                )}

                {provAvailableModels.length > 0 && (() => {
                  const q = provModelSearch.trim().toLowerCase();
                  const filtered = provAvailableModels.filter((m) =>
                    !q || m.toLowerCase().includes(q),
                  );
                  const curDefault = provModel.trim();
                  const checkedCount = Array.from(
                    new Set([curDefault, ...provSelectedModels].filter(Boolean)),
                  ).length;

                  return (
                    <div
                      class="rounded-xl border p-2.5 space-y-2"
                      style={{ background: 'var(--bg-input)', borderColor: 'var(--border-subtle)' }}
                    >
                      <div class="flex flex-wrap items-center justify-between gap-2">
                        <div class="text-[11px] font-medium" style={{ color: 'var(--text-primary)' }}>
                          勾选可在 Bot 中使用的模型（已选 {checkedCount} / {provAvailableModels.length}）
                        </div>
                        <div class="flex items-center gap-2 text-[11px]">
                          <button
                            type="button"
                            onClick={() =>
                              setProvSelectedModels(
                                Array.from(new Set([...provSelectedModels, ...filtered])),
                              )
                            }
                            class="underline cursor-pointer"
                            style={{ color: 'var(--accent)' }}
                          >
                            全选当前
                          </button>
                          <button
                            type="button"
                            onClick={() =>
                              setProvSelectedModels(curDefault ? [curDefault] : [])
                            }
                            class="underline cursor-pointer"
                            style={{ color: 'var(--text-secondary)' }}
                          >
                            仅留默认
                          </button>
                        </div>
                      </div>

                      {provAvailableModels.length > 6 && (
                        <input
                          type="text"
                          value={provModelSearch}
                          onInput={(e) =>
                            setProvModelSearch((e.target as HTMLInputElement).value)
                          }
                          placeholder="搜索模型名称..."
                          class="w-full px-2.5 py-1 rounded-lg border outline-none text-[11px]"
                          style={{
                            background: 'var(--bg-card)',
                            borderColor: 'var(--border-subtle)',
                            color: 'var(--text-primary)',
                          }}
                        />
                      )}

                      <div class="max-h-44 overflow-y-auto space-y-1 pr-0.5">
                        {filtered.length === 0 ? (
                          <div class="text-center py-3 text-[11px]" style={{ color: 'var(--text-muted)' }}>
                            没有匹配的模型
                          </div>
                        ) : (
                          filtered.map((m) => {
                            const isDefault = m === curDefault;
                            const isChecked = isDefault || provSelectedModels.includes(m);
                            return (
                              <div
                                key={m}
                                class="flex items-center justify-between gap-2 px-2 py-1 rounded-lg border transition"
                                style={{
                                  background: isChecked ? 'var(--bg-card)' : 'transparent',
                                  borderColor: isDefault
                                    ? 'var(--accent)'
                                    : isChecked
                                      ? 'var(--border-strong)'
                                      : 'transparent',
                                }}
                              >
                                <label class="flex items-center gap-2 min-w-0 flex-1 cursor-pointer select-none">
                                  <input
                                    type="checkbox"
                                    checked={isChecked}
                                    onChange={() => toggleProvModel(m)}
                                    class="accent-[var(--accent)] cursor-pointer shrink-0"
                                  />
                                  <span class="font-mono text-[11px] truncate" title={m}>
                                    {m}
                                  </span>
                                </label>
                                {isDefault ? (
                                  <span
                                    class="px-1.5 py-0.5 rounded text-[10px] font-medium shrink-0"
                                    style={{
                                      background: 'var(--accent-soft)',
                                      color: 'var(--accent)',
                                    }}
                                  >
                                    默认
                                  </span>
                                ) : (
                                  <button
                                    type="button"
                                    onClick={() => setDefaultProvModel(m)}
                                    class="text-[10px] px-1.5 py-0.5 rounded border cursor-pointer shrink-0 transition hover:opacity-100 opacity-75"
                                    style={{
                                      borderColor: 'var(--border-subtle)',
                                      color: 'var(--text-secondary)',
                                    }}
                                  >
                                    设为默认
                                  </button>
                                )}
                              </div>
                            );
                          })
                        )}
                      </div>
                    </div>
                  );
                })()}
              </form>

              <div class="space-y-2">
                {providers.value.length === 0 ? (
                  <div style={{ color: 'var(--text-muted)' }}>暂未配置模型服务商</div>
                ) : (
                  providers.value.map((p) => (
                    <div
                      key={p.id}
                      class="p-3 rounded-xl border flex flex-col gap-1.5"
                      style={{
                        background: 'var(--bg-card)',
                        borderColor:
                          editingProviderId === p.id ? 'var(--accent)' : 'var(--border-subtle)',
                      }}
                    >
                      <div class="flex flex-wrap items-center justify-between gap-2">
                        <div class="flex flex-wrap items-center gap-1.5">
                          <span class="font-medium text-sm">{p.name}</span>
                          <span class="px-1.5 py-0.5 rounded text-[10px]" style={{ background: 'var(--bg-elevated)', color: 'var(--text-secondary)' }}>
                            {p.kind === 'anthropic' ? 'Anthropic' : 'OpenAI-Compatible'}
                          </span>
                          <span
                            class="px-1.5 py-0.5 rounded text-[10px]"
                            style={{
                              background: p.has_api_key ? 'var(--success-soft)' : 'var(--bg-elevated)',
                              color: p.has_api_key ? 'var(--success)' : 'var(--text-muted)',
                            }}
                          >
                            {p.has_api_key ? 'API Key 已配置' : '无 Key'}
                          </span>
                          {p.models && p.models.length > 1 && (
                            <span
                              class="px-1.5 py-0.5 rounded text-[10px]"
                              style={{ background: 'var(--bg-elevated)', color: 'var(--text-secondary)' }}
                            >
                              {p.models.length} 个模型
                            </span>
                          )}
                        </div>
                        <div class="flex items-center gap-1.5">
                          <button
                            type="button"
                            onClick={() => startEditProvider(p)}
                            class="px-2.5 py-1 rounded border cursor-pointer"
                            style={{ borderColor: 'var(--border-strong)', color: 'var(--text-primary)' }}
                          >
                            编辑
                          </button>
                          <button
                            type="button"
                            onClick={() => onProbe(p.id)}
                            class="px-2.5 py-1 rounded border cursor-pointer"
                            style={{ borderColor: 'var(--accent)', color: 'var(--accent)' }}
                          >
                            一键探测
                          </button>
                          {confirmDeleteProviderId === p.id ? (
                            <>
                              <button
                                type="button"
                                onClick={() => void onDeleteProvider(p.id)}
                                class="px-2 py-1 rounded font-medium cursor-pointer"
                                style={{ background: 'var(--danger)', color: '#fff' }}
                              >
                                确认删除
                              </button>
                              <button
                                type="button"
                                onClick={() => setConfirmDeleteProviderId(null)}
                                class="px-2 py-1 rounded border cursor-pointer"
                                style={{ borderColor: 'var(--border-strong)', color: 'var(--text-secondary)' }}
                              >
                                取消
                              </button>
                            </>
                          ) : (
                            <button
                              type="button"
                              onClick={() => setConfirmDeleteProviderId(p.id)}
                              class="px-2 py-1 rounded border cursor-pointer"
                              style={{ borderColor: 'var(--danger)', color: 'var(--danger)' }}
                            >
                              删除
                            </button>
                          )}
                        </div>
                      </div>
                      <div class="font-mono text-[11px] break-all" style={{ color: 'var(--text-secondary)' }}>
                        {p.base_url} · {p.default_model}
                      </div>
                      {probeMsg[p.id] && <div class="text-[11px]">{probeMsg[p.id]}</div>}
                    </div>
                  ))
                )}
              </div>
            </>
          )}

          {tab === 'roots' && (
            <>
              <form onSubmit={onAddRoot} class="flex gap-2">
                <input
                  type="text"
                  value={newRoot}
                  onInput={(e) => setNewRoot((e.target as HTMLInputElement).value)}
                  placeholder="输入绝对共享目录路径（如 /share/Download，禁止 / /etc /tmp）"
                  class="flex-1 px-3 py-1.5 rounded-lg border font-mono outline-none"
                  style={{ background: 'var(--bg-input)', borderColor: 'var(--border-strong)', color: 'var(--text-primary)' }}
                />
                <button
                  type="submit"
                  class="px-4 py-1.5 rounded-lg font-medium cursor-pointer"
                  style={{ background: 'var(--accent)', color: 'var(--accent-contrast)' }}
                >
                  添加目录
                </button>
              </form>

              <div class="space-y-2">
                {allowedRoots.value.length === 0 ? (
                  <div style={{ color: 'var(--text-muted)' }}>暂未挂载共享目录白名单</div>
                ) : (
                  allowedRoots.value.map((r) => (
                    <div
                      key={r}
                      class="p-3 rounded-xl border space-y-2"
                      style={{ background: 'var(--bg-card)', borderColor: 'var(--border-subtle)' }}
                    >
                      <div class="flex items-center justify-between">
                        <span class="font-mono font-medium">{r}</span>
                        <button
                          type="button"
                          onClick={() => onRemoveRoot(r)}
                          class="text-[11px] cursor-pointer"
                          style={{ color: 'var(--danger)' }}
                        >
                          移除
                        </button>
                      </div>
                      <div class="flex flex-wrap gap-2">
                        {bots.value.map((b) => (
                          <label key={b.id} class="inline-flex items-center gap-1 cursor-pointer">
                            <input
                              type="checkbox"
                              checked={b.allowed_roots.includes(r)}
                              onChange={() => onToggleBotRoot(b.id, r)}
                            />
                            <span>
                              {b.emoji} {b.name}
                            </span>
                          </label>
                        ))}
                      </div>
                    </div>
                  ))
                )}
              </div>
            </>
          )}

          {tab === 'nas' && (
            <div class="space-y-3">
              {!nas ? (
                <div style={{ color: 'var(--text-muted)' }}>正在采集 NAS 系统状态...</div>
              ) : (
                <>
                  <div class="grid grid-cols-2 sm:grid-cols-3 gap-2.5">
                    <div class="p-3 rounded-xl border" style={{ background: 'var(--bg-card)', borderColor: 'var(--border-subtle)' }}>
                      <div style={{ color: 'var(--text-secondary)' }}>可用内存</div>
                      <div class="text-base font-semibold mt-0.5">
                        {nas.mem_available_mb} / {nas.mem_total_mb} MB
                      </div>
                    </div>
                    <div class="p-3 rounded-xl border" style={{ background: 'var(--bg-card)', borderColor: 'var(--border-subtle)' }}>
                      <div style={{ color: 'var(--text-secondary)' }}>CPU 负载 (1/5/15m)</div>
                      <div class="text-base font-semibold mt-0.5">
                        {nas.load_1m.toFixed(2)} / {nas.load_5m.toFixed(2)} / {nas.load_15m.toFixed(2)}
                      </div>
                    </div>
                    <div class="p-3 rounded-xl border" style={{ background: 'var(--bg-card)', borderColor: 'var(--border-subtle)' }}>
                      <div style={{ color: 'var(--text-secondary)' }}>硬盘 SMART</div>
                      <div class="text-base font-semibold mt-0.5">
                        {nas.disks.status} ({nas.disks.source})
                      </div>
                    </div>
                  </div>

                  <div class="p-3 rounded-xl border space-y-1.5" style={{ background: 'var(--bg-card)', borderColor: 'var(--border-subtle)' }}>
                    <div class="font-medium">数据卷容量</div>
                    {nas.volumes.map((v) => (
                      <div key={v.mount_point} class="flex justify-between font-mono text-[11px]">
                        <span>{v.mount_point}</span>
                        <span>
                          已用 {v.used_gb} GB / {v.total_gb} GB ({v.used_pct}%)
                        </span>
                      </div>
                    ))}
                  </div>

                  <div class="p-3 rounded-xl border space-y-1.5" style={{ background: 'var(--bg-card)', borderColor: 'var(--border-subtle)' }}>
                    <div class="font-medium">
                      已发现 QPKG 插件（{nas.qpkgs.length}）
                    </div>
                    {!nas.qpkg_source_available ? (
                      <div style={{ color: 'var(--text-muted)' }}>
                        未检测到 /etc/config/qpkg.conf（非 QTS 宿主机）
                      </div>
                    ) : (
                      nas.qpkgs.map((q) => (
                        <div key={q.name} class="flex justify-between text-[11px]">
                          <span>
                            {q.display_name || q.name} {q.version || ''}
                          </span>
                          <span style={{ color: q.enable ? 'var(--success)' : 'var(--text-muted)' }}>
                            {q.enable ? '运行中' : '已停用'}
                            {q.web_port && Number(q.web_port) > 0 ? ` :${q.web_port}` : ''}
                          </span>
                        </div>
                      ))
                    )}
                  </div>
                </>
              )}
            </div>
          )}

          {tab === 'update' && (
            <div class="space-y-4">
              {/* Version & Action Card */}
              <div
                class="p-4 rounded-xl border space-y-3"
                style={{ background: 'var(--bg-card)', borderColor: 'var(--border-subtle)' }}
              >
                <div class="flex flex-wrap items-center justify-between gap-2">
                  <div>
                    <div class="text-sm font-semibold flex items-center gap-2">
                      <span>当前版本 v{upd?.current_version || '0.1.0'}</span>
                      {upd?.update_available && upd.latest ? (
                        <span
                          class="px-2 py-0.5 rounded-full text-[10px] font-medium"
                          style={{ background: 'var(--warn-soft)', color: 'var(--warn)' }}
                        >
                          有新版 v{upd.latest.version}
                        </span>
                      ) : upd?.last_checked_at ? (
                        <span
                          class="px-2 py-0.5 rounded-full text-[10px]"
                          style={{ background: 'var(--success-soft)', color: 'var(--success)' }}
                        >
                          已是最新
                        </span>
                      ) : null}
                    </div>
                    <div
                      class="text-[11px] mt-0.5"
                      style={{ color: 'var(--text-secondary)' }}
                      title={upd?.qpkg_root || undefined}
                    >
                      {upd?.can_self_install
                        ? '支持在线升级与失败自动回滚'
                        : '支持在线检查与校验，请在 QNAP App Center 安装'}
                    </div>
                  </div>
                  <div class="flex items-center gap-2">
                    <button
                      type="button"
                      disabled={updRunning}
                      onClick={onCheckUpdate}
                      class="px-3 py-1.5 rounded-lg border cursor-pointer disabled:opacity-50"
                      style={{ borderColor: 'var(--border-strong)', color: 'var(--text-primary)' }}
                    >
                      {upd?.stage === 'checking' ? '检查中...' : '检查更新'}
                    </button>
                    {upd?.update_available && upd.latest && (
                      <button
                        type="button"
                        disabled={updRunning}
                        onClick={onInstallUpdate}
                        class="px-3.5 py-1.5 rounded-lg font-medium cursor-pointer disabled:opacity-50"
                        style={{ background: 'var(--accent)', color: 'var(--accent-contrast)' }}
                      >
                        {upd.can_self_install ? `一键更新至 v${upd.latest.version}` : '下载并校验 QPKG'}
                      </button>
                    )}
                  </div>
                </div>

                {/* Live stage / progress bar */}
                {upd && upd.stage !== 'idle' && (() => {
                  const elapsedSec = upd.stage_started_at
                    ? Math.max(0, Math.floor((nowTick - Date.parse(upd.stage_started_at)) / 1000))
                    : 0;
                  const speedText = formatSpeed(upd.download_speed_bps);
                  const canCancel =
                    upd.stage === 'checking' ||
                    upd.stage === 'downloading' ||
                    upd.stage === 'verifying';
                  return (
                    <div
                      class="p-2.5 rounded-lg border space-y-1.5"
                      style={{ background: 'var(--bg-elevated)', borderColor: 'var(--border-subtle)' }}
                    >
                      <div class="flex items-center justify-between gap-2 text-[11px]">
                        <span class="truncate">{upd.stage_detail || stageLabel(upd.stage)}</span>
                        <div class="flex items-center gap-2 shrink-0">
                          {(upd.stage === 'downloading' || upd.stage === 'verifying') && (
                            <span class="font-mono">
                              {upd.progress_pct}% ({formatBytes(upd.download_bytes)} / {formatBytes(upd.total_bytes)}
                              {speedText
                                ? ` · ${speedText}`
                                : upd.stage === 'downloading' && upd.download_bytes === 0 && elapsedSec > 0
                                  ? ` · 已等待 ${elapsedSec}s`
                                  : ''}
                              )
                            </span>
                          )}
                          {canCancel && (
                            <button
                              type="button"
                              onClick={onCancelUpdate}
                              class="px-2 py-0.5 rounded border text-[10px] cursor-pointer hover:opacity-85"
                              style={{ borderColor: 'var(--border-strong)', color: 'var(--text-secondary)' }}
                            >
                              取消
                            </button>
                          )}
                        </div>
                      </div>
                      {(upd.stage === 'downloading' ||
                        upd.stage === 'verifying' ||
                        upd.stage === 'installing' ||
                        upd.stage === 'restarting') && (
                        <div class="w-full h-1.5 rounded-full overflow-hidden" style={{ background: 'var(--bg-input)' }}>
                          <div
                            class="h-full transition-all"
                            style={{
                              width: `${upd.stage === 'downloading' ? Math.max(4, upd.progress_pct) : 100}%`,
                              background: 'var(--accent)',
                            }}
                          />
                        </div>
                      )}
                      {upd.stage === 'downloading' && upd.download_bytes === 0 && elapsedSec >= 10 && (
                        <div class="text-[11px]" style={{ color: 'var(--warn)' }}>
                          正在等待下载服务器响应（可能正在重定向至海外节点，超过 90 秒无响应将自动中止）。若当前网络直连较慢，可继续等待，或点击右侧「取消」在下方配置下载镜像/代理，也可直接手工上传 .qpkg 安装包。
                        </div>
                      )}
                      {upd.stage === 'downloaded' && upd.downloaded_path && (
                        <div class="font-mono text-[11px] break-all" style={{ color: 'var(--success)' }}>
                          已校验保存至：{upd.downloaded_path}
                        </div>
                      )}
                      {upd.error && (
                        <div class="text-[11px]" style={{ color: 'var(--danger)' }}>
                          {upd.error}
                        </div>
                      )}
                    </div>
                  );
                })()}

                {/* Last upgrade / rollback outcome (compact single-line when succeeded) */}
                {upd?.last_install && (
                  <div
                    class="px-3 py-2 rounded-lg border text-[11px] flex flex-wrap items-center justify-between gap-2"
                    style={{
                      background:
                        upd.last_install.status === 'succeeded'
                          ? 'var(--success-soft)'
                          : 'var(--warn-soft)',
                      borderColor:
                        upd.last_install.status === 'succeeded'
                          ? 'var(--success)'
                          : 'var(--warn)',
                    }}
                  >
                    <span class="font-medium">
                      上次升级：v{upd.last_install.from_version} → v{upd.last_install.to_version} ·{' '}
                      {upd.last_install.status === 'succeeded'
                        ? '成功'
                        : upd.last_install.status === 'rolled_back'
                          ? '已回滚'
                          : upd.last_install.status}
                    </span>
                    <span class="opacity-80 font-mono text-[10.5px]">
                      {formatDateTime(upd.last_install.finished_at)}
                    </span>
                    {upd.last_install.status !== 'succeeded' && upd.last_install.message && (
                      <div class="w-full opacity-85">{upd.last_install.message}</div>
                    )}
                  </div>
                )}

                {/* Release details (shown only when an update is available or release notes exist) */}
                {upd?.latest && (() => {
                  const cleanBody = (upd.latest.body || '')
                    .split('\n')
                    .filter((line) => !/github\.com|full changelog/i.test(line))
                    .join('\n')
                    .trim();
                  if (!upd.update_available && !cleanBody) return null;
                  return (
                    <div
                      class="p-3 rounded-lg border space-y-1.5"
                      style={{ background: 'var(--bg-modal)', borderColor: 'var(--border-subtle)' }}
                    >
                      <div class="flex flex-wrap items-center justify-between gap-2">
                        <div class="font-medium text-xs">
                          {upd.latest.name}
                          {upd.latest.prerelease && (
                            <span
                              class="ml-1.5 px-1.5 py-0.5 rounded text-[10px]"
                              style={{ background: 'var(--warn-soft)', color: 'var(--warn)' }}
                            >
                              预发布
                            </span>
                          )}
                        </div>
                        <span class="font-mono text-[11px]" style={{ color: 'var(--text-muted)' }}>
                          {formatBytes(upd.latest.asset_size)}
                        </span>
                      </div>
                      {cleanBody && (
                        <pre
                          class="whitespace-pre-wrap font-sans text-[11px] max-h-40 overflow-y-auto pt-1 border-t"
                          style={{ color: 'var(--text-secondary)', borderColor: 'var(--border-subtle)' }}
                        >
                          {cleanBody}
                        </pre>
                      )}
                    </div>
                  );
                })()}

                <div class="flex flex-wrap justify-between gap-2 text-[11px]" style={{ color: 'var(--text-muted)' }}>
                  <span>上次检查：{upd?.last_checked_at ? formatDateTime(upd.last_checked_at) : '尚未检查'}</span>
                  <span>下次自动检查：{upd?.next_check_at ? formatDateTime(upd.next_check_at) : '已关闭'}</span>
                </div>
              </div>

              {/* Manual QPKG Upload Card */}
              <form
                onSubmit={onUploadManualPackage}
                class="p-4 rounded-xl border space-y-3"
                style={{ background: 'var(--bg-card)', borderColor: 'var(--border-subtle)' }}
              >
                <div>
                  <div class="font-medium">手工上传安装包更新</div>
                  <div class="text-[11px] mt-0.5" style={{ color: 'var(--text-secondary)' }}>
                    直接上传本地 <code>.qpkg</code> 安装包；自动校验 QPKG 签名头与可选 SHA-256，并在升级前备份旧版支持失败回滚
                  </div>
                </div>

                <label
                  onDragOver={(e) => {
                    e.preventDefault();
                    setDragActive(true);
                  }}
                  onDragLeave={() => setDragActive(false)}
                  onDrop={(e) => {
                    e.preventDefault();
                    setDragActive(false);
                    const f = e.dataTransfer?.files?.[0];
                    if (f) setManualFile(f);
                  }}
                  class="flex flex-col items-center justify-center gap-1.5 p-4 rounded-xl border border-dashed cursor-pointer text-center transition"
                  style={{
                    background: dragActive ? 'var(--accent-soft)' : 'var(--bg-input)',
                    borderColor: dragActive || manualFile ? 'var(--accent)' : 'var(--border-strong)',
                  }}
                >
                  <input
                    type="file"
                    accept=".qpkg"
                    disabled={updRunning}
                    onChange={(e) => {
                      const f = (e.target as HTMLInputElement).files?.[0] || null;
                      setManualFile(f);
                    }}
                    class="hidden"
                  />
                  {manualFile ? (
                    <>
                      <div class="font-mono text-xs font-medium break-all" style={{ color: 'var(--text-primary)' }}>
                        📦 {manualFile.name}
                      </div>
                      <div class="text-[11px]" style={{ color: 'var(--text-secondary)' }}>
                        {formatBytes(manualFile.size)} · 点击可重新选择文件
                      </div>
                    </>
                  ) : (
                    <>
                      <div class="text-xs font-medium" style={{ color: 'var(--text-primary)' }}>
                        点击选择或拖拽 <code>.qpkg</code> 安装包到此处
                      </div>
                      <div class="text-[11px]" style={{ color: 'var(--text-muted)' }}>
                        流式写入磁盘，最大支持 80 MB
                      </div>
                    </>
                  )}
                </label>

                {uploadPct !== null && (
                  <div class="space-y-1 text-[11px]">
                    <div class="flex justify-between" style={{ color: 'var(--text-secondary)' }}>
                      <span>{uploadPct < 100 ? '正在上传安装包...' : '上传完成，正在校验安装包...'}</span>
                      <span class="font-mono">{uploadPct}%</span>
                    </div>
                    <div class="w-full h-1.5 rounded-full overflow-hidden" style={{ background: 'var(--bg-input)' }}>
                      <div
                        class="h-full transition-all"
                        style={{ width: `${Math.max(3, uploadPct)}%`, background: 'var(--accent)' }}
                      />
                    </div>
                  </div>
                )}

                <div class="flex flex-wrap items-center gap-2">
                  <input
                    type="text"
                    value={manualSha}
                    onInput={(e) => setManualSha((e.target as HTMLInputElement).value)}
                    placeholder="可选：64 位 SHA-256 校验值"
                    class="flex-1 min-w-[200px] px-2.5 py-1.5 rounded-lg border font-mono outline-none"
                    style={{ background: 'var(--bg-input)', borderColor: 'var(--border-strong)', color: 'var(--text-primary)' }}
                  />
                  {manualFile && !updRunning && (
                    <button
                      type="button"
                      onClick={() => setManualFile(null)}
                      class="px-3 py-1.5 rounded-lg border cursor-pointer"
                      style={{ borderColor: 'var(--border-strong)', color: 'var(--text-secondary)' }}
                    >
                      清空
                    </button>
                  )}
                  <button
                    type="submit"
                    disabled={updRunning || !manualFile}
                    class="px-4 py-1.5 rounded-lg font-medium cursor-pointer disabled:opacity-45"
                    style={{ background: 'var(--accent)', color: 'var(--accent-contrast)' }}
                  >
                    {uploadPct !== null
                      ? `上传中 ${uploadPct}%`
                      : upd?.can_self_install
                        ? '上传并安装更新'
                        : '上传并校验 QPKG'}
                  </button>
                </div>
              </form>

              {/* Policy Form */}
              <form
                onSubmit={onSaveUpdateConfig}
                class="p-4 rounded-xl border space-y-3"
                style={{ background: 'var(--bg-card)', borderColor: 'var(--border-subtle)' }}
              >
                <div class="font-medium">自动更新策略</div>

                <div class="space-y-2">
                  <label class="flex items-center gap-2 cursor-pointer">
                    <input
                      type="checkbox"
                      checked={updEnabled}
                      onChange={(e) => setUpdEnabled((e.target as HTMLInputElement).checked)}
                    />
                    <span>开启后台定时检查更新（无新版时零写盘，保护 NAS 硬盘休眠）</span>
                  </label>
                  <label class="flex items-center gap-2 cursor-pointer">
                    <input
                      type="checkbox"
                      checked={updAutoInstall}
                      onChange={(e) => setUpdAutoInstall((e.target as HTMLInputElement).checked)}
                    />
                    <span>发现新版本后自动静默升级（仅在所有 Bot 空闲且非内存低压时执行）</span>
                  </label>
                  <label class="flex items-center gap-2 cursor-pointer">
                    <input
                      type="checkbox"
                      checked={updPrerelease}
                      onChange={(e) => setUpdPrerelease((e.target as HTMLInputElement).checked)}
                    />
                    <span>包含预发布测试版本</span>
                  </label>
                </div>

                <div class="grid grid-cols-1 sm:grid-cols-2 gap-2.5">
                  <div>
                    <div class="mb-1" style={{ color: 'var(--text-secondary)' }}>更新源（owner/repo）</div>
                    <input
                      type="text"
                      required
                      value={updRepo}
                      onInput={(e) => setUpdRepo((e.target as HTMLInputElement).value)}
                      placeholder="owner/repo"
                      class="w-full px-2.5 py-1.5 rounded-lg border font-mono outline-none"
                      style={{ background: 'var(--bg-input)', borderColor: 'var(--border-strong)', color: 'var(--text-primary)' }}
                    />
                  </div>
                  <div>
                    <div class="mb-1" style={{ color: 'var(--text-secondary)' }}>检查周期（1–10080 分钟）</div>
                    <input
                      type="number"
                      min={1}
                      max={10080}
                      value={updInterval}
                      onInput={(e) => setUpdInterval(Number((e.target as HTMLInputElement).value) || 360)}
                      class="w-full px-2.5 py-1.5 rounded-lg border font-mono outline-none"
                      style={{ background: 'var(--bg-input)', borderColor: 'var(--border-strong)', color: 'var(--text-primary)' }}
                    />
                  </div>
                  <div>
                    <div class="mb-1" style={{ color: 'var(--text-secondary)' }}>下载加速镜像前缀（可选，仍强制 SHA-256 校验）</div>
                    <input
                      type="url"
                      value={updMirror}
                      onInput={(e) => setUpdMirror((e.target as HTMLInputElement).value)}
                      placeholder="如 https://mirror.example.com/"
                      class="w-full px-2.5 py-1.5 rounded-lg border font-mono outline-none"
                      style={{ background: 'var(--bg-input)', borderColor: 'var(--border-strong)', color: 'var(--text-primary)' }}
                    />
                  </div>
                  <div>
                    <div class="mb-1" style={{ color: 'var(--text-secondary)' }}>HTTP / SOCKS5 代理（可选）</div>
                    <input
                      type="text"
                      value={updProxy}
                      onInput={(e) => setUpdProxy((e.target as HTMLInputElement).value)}
                      placeholder="如 http://192.168.1.2:7890"
                      class="w-full px-2.5 py-1.5 rounded-lg border font-mono outline-none"
                      style={{ background: 'var(--bg-input)', borderColor: 'var(--border-strong)', color: 'var(--text-primary)' }}
                    />
                  </div>
                </div>

                <div class="space-y-1.5">
                  <div class="flex items-center justify-between">
                    <span style={{ color: 'var(--text-secondary)' }}>
                      访问令牌（可选，提高更新接口限额或私有源鉴权；加密存 vault.bin）
                    </span>
                    {upd?.config.has_github_token && (
                      <span
                        class="px-1.5 py-0.5 rounded text-[10px]"
                        style={{ background: 'var(--success-soft)', color: 'var(--success)' }}
                      >
                        已配置令牌
                      </span>
                    )}
                  </div>
                  <div class="flex flex-wrap items-center gap-2">
                    <input
                      type="password"
                      value={updToken}
                      onInput={(e) => setUpdToken((e.target as HTMLInputElement).value)}
                      placeholder={upd?.config.has_github_token ? '留空保留现有令牌，输入新值可覆盖' : '输入访问令牌（只写不回显）'}
                      class="flex-1 min-w-[200px] px-2.5 py-1.5 rounded-lg border outline-none"
                      style={{ background: 'var(--bg-input)', borderColor: 'var(--border-strong)', color: 'var(--text-primary)' }}
                    />
                    {upd?.config.has_github_token && (
                      <label class="inline-flex items-center gap-1 cursor-pointer text-[11px]">
                        <input
                          type="checkbox"
                          checked={updClearToken}
                          onChange={(e) => setUpdClearToken((e.target as HTMLInputElement).checked)}
                        />
                        <span>清除</span>
                      </label>
                    )}
                    <button
                      type="submit"
                      disabled={updBusy}
                      class="px-4 py-1.5 rounded-lg font-medium cursor-pointer disabled:opacity-50"
                      style={{ background: 'var(--accent)', color: 'var(--accent-contrast)' }}
                    >
                      保存配置
                    </button>
                  </div>
                </div>
              </form>
            </div>
          )}

          {tab === 'appearance' && (
            <div class="space-y-4">
              <div class="p-3.5 rounded-xl border flex items-center justify-between" style={{ background: 'var(--bg-card)', borderColor: 'var(--border-subtle)' }}>
                <div>
                  <div class="font-medium">界面主题（Calm by default）</div>
                  <div style={{ color: 'var(--text-secondary)' }}>Midnight 深色护眼 / Daylight 浅色日间</div>
                </div>
                <div class="flex gap-2">
                  <button
                    type="button"
                    onClick={() => onSwitchTheme('midnight')}
                    class="px-3 py-1.5 rounded-lg border cursor-pointer"
                    style={{
                      background: theme.value === 'midnight' ? 'var(--accent)' : 'transparent',
                      color: theme.value === 'midnight' ? 'var(--accent-contrast)' : 'var(--text-primary)',
                      borderColor: 'var(--border-strong)',
                    }}
                  >
                    🌙 Midnight
                  </button>
                  <button
                    type="button"
                    onClick={() => onSwitchTheme('daylight')}
                    class="px-3 py-1.5 rounded-lg border cursor-pointer"
                    style={{
                      background: theme.value === 'daylight' ? 'var(--accent)' : 'transparent',
                      color: theme.value === 'daylight' ? 'var(--accent-contrast)' : 'var(--text-primary)',
                      borderColor: 'var(--border-strong)',
                    }}
                  >
                    ☀️ Daylight
                  </button>
                </div>
              </div>

              <div class="p-3.5 rounded-xl border flex items-center justify-between" style={{ background: 'var(--bg-card)', borderColor: 'var(--border-subtle)' }}>
                <div>
                  <div class="font-medium">退出管理员登录</div>
                  <div style={{ color: 'var(--text-secondary)' }}>立即吊销当前 HttpOnly 会话 Cookie</div>
                </div>
                <button
                  type="button"
                  onClick={onLogout}
                  class="px-3 py-1.5 rounded-lg border cursor-pointer"
                  style={{ borderColor: 'var(--danger)', color: 'var(--danger)' }}
                >
                  退出登录
                </button>
              </div>
            </div>
          )}

          {tab === 'audit' && (
            <div class="space-y-2">
              {!audit ? (
                <div style={{ color: 'var(--text-muted)' }}>加载中...</div>
              ) : (
                <>
                  <div class="flex items-center justify-between">
                    <span class="font-medium">SHA-256 哈希链审计日志</span>
                    <span style={{ color: audit.chain_valid ? 'var(--success)' : 'var(--danger)' }}>
                      {audit.chain_valid ? '✓ 哈希链校验通过' : '✕ 检测到链损坏'}
                    </span>
                  </div>
                  <div class="space-y-1.5">
                    {audit.entries.map((a) => (
                      <div
                        key={a.id}
                        class="p-2 rounded-lg border font-mono text-[11px]"
                        style={{ background: 'var(--bg-card)', borderColor: 'var(--border-subtle)' }}
                      >
                        <div class="flex justify-between">
                          <span>
                            #{a.seq} [{a.actor}] {a.action} → {a.outcome}
                          </span>
                          <span style={{ color: 'var(--text-muted)' }}>{a.hash.slice(0, 10)}</span>
                        </div>
                        <div style={{ color: 'var(--text-secondary)' }}>
                          {a.target} {a.detail}
                        </div>
                      </div>
                    ))}
                  </div>
                </>
              )}
            </div>
          )}
          </div>
        </div>
      </div>
    </div>
  );
}
