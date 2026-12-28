import { useEffect, useState } from 'preact/hooks';
import { api } from '../api/client';
import {
  allowedRoots,
  applyTheme,
  bots,
  loadBootstrap,
  providers,
  showSettings,
  showToast,
  theme,
} from '../state/store';
import type { NasOverview, ProviderKind } from '../types';

type Tab = 'providers' | 'roots' | 'nas' | 'appearance' | 'audit';

export function SettingsModal() {
  const [tab, setTab] = useState<Tab>('providers');
  const [provName, setProvName] = useState('');
  const [provKind, setProvKind] = useState<ProviderKind>('openai_compat');
  const [provBaseUrl, setProvBaseUrl] = useState('https://api.deepseek.com/v1');
  const [provModel, setProvModel] = useState('deepseek-chat');
  const [provKey, setProvKey] = useState('');
  const [probeMsg, setProbeMsg] = useState<Record<string, string>>({});

  const [newRoot, setNewRoot] = useState('');
  const [nas, setNas] = useState<NasOverview | null>(null);
  const [audit, setAudit] = useState<{ entries: any[]; chain_valid: boolean } | null>(null);

  useEffect(() => {
    if (!showSettings.value) return;
    if (tab === 'nas') {
      void api.nasOverview().then(setNas).catch(() => {});
    } else if (tab === 'audit') {
      void api.listAudit(50).then(setAudit).catch(() => {});
    }
  }, [showSettings.value, tab]);

  if (!showSettings.value) return null;

  async function onAddProvider(e: Event) {
    e.preventDefault();
    try {
      await api.upsertProvider({
        name: provName.trim(),
        kind: provKind,
        base_url: provBaseUrl.trim(),
        default_model: provModel.trim(),
        api_key: provKey.trim() || undefined,
        enabled: true,
      });
      setProvName('');
      setProvKey('');
      showToast('服务商已保存（API Key 已加密写入 vault.bin）');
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
    } catch (err: any) {
      setProbeMsg((p) => ({ ...p, [id]: `❌ ${err?.message || '探测失败'}` }));
    }
  }

  async function onDeleteProvider(id: string) {
    try {
      await api.deleteProvider(id);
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

  return (
    <div
      class="fixed inset-0 z-50 flex items-center justify-center p-4 bg-black/55"
      onClick={() => (showSettings.value = false)}
    >
      <div
        class="w-full max-w-2xl max-h-[86vh] flex flex-col rounded-2xl border shadow-2xl overflow-hidden"
        style={{ background: 'var(--bg-panel)', borderColor: 'var(--border-subtle)' }}
        onClick={(e) => e.stopPropagation()}
      >
        <div class="px-5 py-3.5 border-b flex items-center justify-between" style={{ borderColor: 'var(--border-subtle)' }}>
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

        <div class="px-5 pt-2.5 flex gap-2 border-b pb-2 text-xs overflow-x-auto" style={{ borderColor: 'var(--border-subtle)' }}>
          {(
            [
              ['providers', '模型服务商'],
              ['roots', '白名单目录'],
              ['nas', 'NAS 概览'],
              ['appearance', '主题与账户'],
              ['audit', '安全审计链'],
            ] as Array<[Tab, string]>
          ).map(([k, label]) => (
            <button
              key={k}
              type="button"
              onClick={() => setTab(k)}
              class="px-3 py-1.5 rounded-lg cursor-pointer shrink-0"
              style={{
                background: tab === k ? 'var(--accent-soft)' : 'transparent',
                color: tab === k ? 'var(--accent)' : 'var(--text-secondary)',
              }}
            >
              {label}
            </button>
          ))}
        </div>

        <div class="flex-1 overflow-y-auto p-5 text-xs space-y-4">
          {tab === 'providers' && (
            <>
              <form
                onSubmit={onAddProvider}
                class="p-3.5 rounded-xl border space-y-2.5"
                style={{ background: 'var(--bg-card)', borderColor: 'var(--border-subtle)' }}
              >
                <div class="font-medium">添加 / 更新模型服务商（API Key 只写不回显）</div>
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
                  <input
                    type="text"
                    required
                    value={provModel}
                    onInput={(e) => setProvModel((e.target as HTMLInputElement).value)}
                    placeholder="默认模型（如 deepseek-chat）"
                    class="px-2.5 py-1.5 rounded-lg border outline-none"
                    style={{ background: 'var(--bg-input)', borderColor: 'var(--border-strong)', color: 'var(--text-primary)' }}
                  />
                </div>
                <div class="flex gap-2">
                  <input
                    type="password"
                    value={provKey}
                    onInput={(e) => setProvKey((e.target as HTMLInputElement).value)}
                    placeholder="API Key（可选；局域网 Ollama 可留空）"
                    class="flex-1 px-2.5 py-1.5 rounded-lg border outline-none"
                    style={{ background: 'var(--bg-input)', borderColor: 'var(--border-strong)', color: 'var(--text-primary)' }}
                  />
                  <button
                    type="submit"
                    class="px-4 py-1.5 rounded-lg font-medium cursor-pointer"
                    style={{ background: 'var(--accent)', color: '#0b1120' }}
                  >
                    保存
                  </button>
                </div>
              </form>

              <div class="space-y-2">
                {providers.value.length === 0 ? (
                  <div style={{ color: 'var(--text-muted)' }}>暂未配置模型服务商</div>
                ) : (
                  providers.value.map((p) => (
                    <div
                      key={p.id}
                      class="p-3 rounded-xl border flex flex-col gap-1.5"
                      style={{ background: 'var(--bg-card)', borderColor: 'var(--border-subtle)' }}
                    >
                      <div class="flex items-center justify-between gap-2">
                        <div>
                          <span class="font-medium text-sm">{p.name}</span>
                          <span class="ml-2 px-1.5 py-0.5 rounded text-[10px]" style={{ background: 'var(--bg-elevated)' }}>
                            {p.kind}
                          </span>
                          <span
                            class="ml-2 px-1.5 py-0.5 rounded text-[10px]"
                            style={{
                              background: p.has_api_key ? 'var(--success-soft)' : 'var(--bg-elevated)',
                              color: p.has_api_key ? 'var(--success)' : 'var(--text-muted)',
                            }}
                          >
                            {p.has_api_key ? 'API Key 已配置' : '无 Key'}
                          </span>
                        </div>
                        <div class="flex gap-1.5">
                          <button
                            type="button"
                            onClick={() => onProbe(p.id)}
                            class="px-2.5 py-1 rounded border cursor-pointer"
                            style={{ borderColor: 'var(--accent)', color: 'var(--accent)' }}
                          >
                            一键探测
                          </button>
                          <button
                            type="button"
                            onClick={() => onDeleteProvider(p.id)}
                            class="px-2 py-1 rounded border cursor-pointer"
                            style={{ borderColor: 'var(--danger)', color: 'var(--danger)' }}
                          >
                            删除
                          </button>
                        </div>
                      </div>
                      <div class="font-mono text-[11px]" style={{ color: 'var(--text-secondary)' }}>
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
                  style={{ background: 'var(--accent)', color: '#0b1120' }}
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
                            {q.web_port ? ` :${q.web_port}` : ''}
                          </span>
                        </div>
                      ))
                    )}
                  </div>
                </>
              )}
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
                      color: theme.value === 'midnight' ? '#0b1120' : 'var(--text-primary)',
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
                      color: theme.value === 'daylight' ? '#0b1120' : 'var(--text-primary)',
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
                  <div class="space-y-1.5 max-h-80 overflow-y-auto">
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
  );
}
