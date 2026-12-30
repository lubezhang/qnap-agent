import { useEffect, useState } from 'preact/hooks';
import { api } from '../api/client';
import { bots, showToast, telegramChannel } from '../state/store';

function formatDateTime(iso?: string | null): string {
  if (!iso) return '';
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return iso;
  return d.toLocaleString('zh-CN');
}

export function TelegramMessagingPanel() {
  const view = telegramChannel.value;
  const visibleBots = bots.value.filter((b) => !b.hidden);

  const [showSetupForm, setShowSetupForm] = useState(false);
  const [token, setToken] = useState('');
  const [showToken, setShowToken] = useState(false);
  const [showProxy, setShowProxy] = useState(false);
  const [proxyUrl, setProxyUrl] = useState('');
  const [defaultBotId, setDefaultBotId] = useState('xiaozhi');
  const [busy, setBusy] = useState(false);
  const [confirmDisconnect, setConfirmDisconnect] = useState(false);
  const [copiedCode, setCopiedCode] = useState(false);

  useEffect(() => {
    void api
      .getTelegramChannel()
      .then((res) => {
        telegramChannel.value = res;
        setProxyUrl(res.proxy_url || '');
        setDefaultBotId(res.default_bot_id || 'xiaozhi');
        if (res.proxy_url) setShowProxy(true);
      })
      .catch(() => {});
  }, []);

  const configured = Boolean(view?.configured);
  const linked = Boolean(view?.linked);
  const isEditingToken = !configured || showSetupForm;

  async function onSubmitToken(e: Event) {
    e.preventDefault();
    if (!token.trim() || busy) return;
    setBusy(true);
    try {
      const res = await api.configureTelegramChannel({
        bot_token: token.trim(),
        proxy_url: proxyUrl.trim() || undefined,
        default_bot_id: defaultBotId || 'xiaozhi',
      });
      telegramChannel.value = res;
      setToken('');
      setShowSetupForm(false);
      showToast(
        res.linked
          ? `Telegram 机器人 @${res.bot_username || ''} 已连接`
          : `已校验 @${res.bot_username || ''}，请点击链接完成账号配对`,
      );
    } catch (err: any) {
      showToast(err?.message || '验证 Telegram Bot Token 失败', 'error');
    } finally {
      setBusy(false);
    }
  }

  async function onRegenerateCode() {
    if (busy) return;
    setBusy(true);
    try {
      const res = await api.regenerateTelegramCode();
      telegramChannel.value = res;
      showToast('已生成新的配对码，请在 Telegram 中完成绑定');
    } catch (err: any) {
      showToast(err?.message || '重新生成配对码失败', 'error');
    } finally {
      setBusy(false);
    }
  }

  async function onToggleEnabled() {
    if (!view || busy) return;
    setBusy(true);
    try {
      const res = await api.patchTelegramChannel({ enabled: !view.enabled });
      telegramChannel.value = res;
      showToast(res.enabled ? '已恢复 Telegram 消息监听' : '已暂停 Telegram 消息监听');
    } catch (err: any) {
      showToast(err?.message || '切换状态失败', 'error');
    } finally {
      setBusy(false);
    }
  }

  async function onChangeDefaultBot(nextBotId: string) {
    setDefaultBotId(nextBotId);
    if (!configured) return;
    try {
      const res = await api.patchTelegramChannel({ default_bot_id: nextBotId });
      telegramChannel.value = res;
      showToast('已更新 Telegram 默认对话角色');
    } catch (err: any) {
      showToast(err?.message || '更新默认角色失败', 'error');
    }
  }

  async function onSaveProxy() {
    if (!configured || busy) return;
    setBusy(true);
    try {
      const res = await api.patchTelegramChannel({
        proxy_url: proxyUrl.trim() || null,
      });
      telegramChannel.value = res;
      showToast(res.proxy_url ? '已保存 Telegram 网络代理' : '已清除网络代理');
    } catch (err: any) {
      showToast(err?.message || '更新代理失败', 'error');
    } finally {
      setBusy(false);
    }
  }

  async function onTestConnection() {
    if (busy) return;
    setBusy(true);
    try {
      const res = await api.testTelegramChannel();
      telegramChannel.value = res;
      showToast(
        res.linked
          ? '测试消息已发送到你的 Telegram'
          : `Bot @${res.bot_username || ''} 连通正常（尚未配对账号）`,
      );
    } catch (err: any) {
      showToast(err?.message || '测试连接失败', 'error');
    } finally {
      setBusy(false);
    }
  }

  async function onDisconnect() {
    if (busy) return;
    setBusy(true);
    try {
      const res = await api.disconnectTelegramChannel();
      telegramChannel.value = res;
      setConfirmDisconnect(false);
      setShowSetupForm(false);
      setToken('');
      showToast('已断开 Telegram 连接并清除本地 Token');
    } catch (err: any) {
      showToast(err?.message || '断开连接失败', 'error');
    } finally {
      setBusy(false);
    }
  }

  async function copyPairingCommand() {
    const cmd = view?.pairing_code ? `/start ${view.pairing_code}` : '';
    if (!cmd) return;
    try {
      await navigator.clipboard.writeText(cmd);
      setCopiedCode(true);
      window.setTimeout(() => setCopiedCode(false), 1800);
    } catch {
      showToast('复制失败，请手动选中复制', 'warn');
    }
  }

  return (
    <div class="space-y-4">
      <div class="text-sm font-semibold">消息通道（Messaging）</div>

      {/* Telegram Channel Header (matches OpenMausBot Messaging -> Telegram aesthetic) */}
      <div class="flex items-center justify-between gap-3">
        <div class="flex items-center gap-3 min-w-0">
          <span
            class="w-10 h-10 rounded-full shrink-0 flex items-center justify-center shadow-sm"
            style={{ background: '#26A5E4', color: '#ffffff' }}
          >
            <svg width="20" height="20" viewBox="0 0 24 24" fill="currentColor">
              <path d="M20.665 3.717 2.935 10.554c-1.21.486-1.203 1.161-.222 1.462l4.552 1.42 10.532-6.645c.498-.303.953-.14.579.192l-8.533 7.701h-.002l.002.001-.314 4.692c.46 0 .663-.211.921-.46l2.211-2.15 4.599 3.397c.848.467 1.457.227 1.668-.785l3.019-14.228c.309-1.239-.473-1.8-1.282-1.434Z" />
            </svg>
          </span>
          <div class="min-w-0">
            <div class="flex items-center gap-2 flex-wrap">
              <span class="text-sm font-semibold">Telegram</span>
              {configured && (
                <span
                  class="px-2 py-0.5 rounded-full text-[10px] font-medium"
                  style={{
                    background:
                      view?.status === 'connected'
                        ? 'var(--success-soft)'
                        : view?.status === 'error'
                          ? 'var(--danger-soft)'
                          : 'var(--warn-soft)',
                    color:
                      view?.status === 'connected'
                        ? 'var(--success)'
                        : view?.status === 'error'
                          ? 'var(--danger)'
                          : 'var(--warn)',
                  }}
                >
                  {view?.status === 'connected'
                    ? '已连接'
                    : view?.status === 'pairing'
                      ? '等待配对'
                      : view?.status === 'paused'
                        ? '已暂停'
                        : view?.status === 'error'
                          ? '连接异常'
                          : '已配置'}
                </span>
              )}
            </div>
            <div class="text-xs mt-0.5" style={{ color: 'var(--text-secondary)' }}>
              直接通过 Telegram 机器人使用文字或图片与 QnapAgent 对话（无需 Composio）
            </div>
          </div>
        </div>
      </div>

      {/* Step 1: Create / Configure Bot Token Card */}
      {isEditingToken && (
        <form
          onSubmit={onSubmitToken}
          class="p-4 rounded-2xl border space-y-3.5"
          style={{
            background: 'var(--bg-card)',
            borderColor: 'var(--border-subtle)',
          }}
        >
          <div class="space-y-1">
            <div class="text-[13px] font-semibold">1. 创建 Telegram 机器人</div>
            <p class="text-xs leading-relaxed" style={{ color: 'var(--text-secondary)' }}>
              向 BotFather 发送 <code class="px-1 py-0.5 rounded" style={{ background: 'var(--bg-elevated)' }}>/newbot</code> 创建专属机器人，并将生成的 Token 粘贴到下方。请为 QnapAgent 使用单独的新机器人。
            </p>
            <a
              href="https://t.me/BotFather"
              target="_blank"
              rel="noopener noreferrer"
              class="inline-flex items-center gap-1 text-xs font-medium pt-0.5 hover:underline"
              style={{ color: '#38bdf8' }}
            >
              <span>打开 BotFather</span>
              <svg width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2">
                <path d="M18 13v6a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h6" />
                <polyline points="15 3 21 3 21 9" />
                <line x1="10" y1="14" x2="21" y2="3" />
              </svg>
            </a>
          </div>

          <div class="space-y-1.5">
            <div class="flex items-center justify-between">
              <label class="text-xs font-medium">Bot token</label>
              <button
                type="button"
                onClick={() => setShowToken((v) => !v)}
                class="text-[11px] cursor-pointer"
                style={{ color: 'var(--text-muted)' }}
              >
                {showToken ? '隐藏' : '显示'}
              </button>
            </div>
            <input
              type={showToken ? 'text' : 'password'}
              value={token}
              onInput={(e) => setToken((e.target as HTMLInputElement).value)}
              placeholder="123456789:ABCdefGHIjklMNOpqrSTUvwxYZ..."
              autoComplete="off"
              class="w-full px-3 py-2 rounded-xl border text-xs font-mono outline-none"
              style={{
                background: 'var(--bg-input)',
                borderColor: 'var(--border-strong)',
                color: 'var(--text-primary)',
              }}
            />
          </div>

          {/* Optional Proxy & Default Bot */}
          <div class="space-y-2">
            <button
              type="button"
              onClick={() => setShowProxy((v) => !v)}
              class="text-[11px] cursor-pointer hover:underline"
              style={{ color: 'var(--text-secondary)' }}
            >
              {showProxy ? '▾ 收起高级选项（代理与默认角色）' : '▸ 高级选项（国内网络代理 / 默认对话角色）'}
            </button>
            {showProxy && (
              <div class="grid grid-cols-1 sm:grid-cols-2 gap-2.5 pt-1">
                <div class="space-y-1">
                  <label class="text-[11px]" style={{ color: 'var(--text-secondary)' }}>
                    HTTP / SOCKS5 代理（可选）
                  </label>
                  <input
                    type="text"
                    value={proxyUrl}
                    onInput={(e) => setProxyUrl((e.target as HTMLInputElement).value)}
                    placeholder="http://127.0.0.1:7890 或 socks5h://..."
                    class="w-full px-2.5 py-1.5 rounded-xl border text-xs font-mono outline-none"
                    style={{
                      background: 'var(--bg-input)',
                      borderColor: 'var(--border-subtle)',
                      color: 'var(--text-primary)',
                    }}
                  />
                </div>
                <div class="space-y-1">
                  <label class="text-[11px]" style={{ color: 'var(--text-secondary)' }}>
                    默认对话角色
                  </label>
                  <select
                    value={defaultBotId}
                    onChange={(e) => setDefaultBotId((e.target as HTMLSelectElement).value)}
                    class="w-full px-2.5 py-1.5 rounded-xl border text-xs outline-none"
                    style={{
                      background: 'var(--bg-input)',
                      borderColor: 'var(--border-subtle)',
                      color: 'var(--text-primary)',
                    }}
                  >
                    {visibleBots.map((b) => (
                      <option key={b.id} value={b.id}>
                        {b.emoji} {b.name}
                      </option>
                    ))}
                  </select>
                </div>
              </div>
            )}
          </div>

          <p class="text-[11px] leading-relaxed" style={{ color: 'var(--text-secondary)' }}>
            仅绑定你本人的 Telegram 账号。任何拥有访问权限的人在 NAS 服务运行期间都可以让 QnapAgent 代你执行操作。Token 将加密保存在本地 <code class="font-mono">vault.bin</code> 中。
          </p>

          <div class="flex items-center gap-2 pt-0.5">
            <button
              type="submit"
              disabled={!token.trim() || busy}
              class="px-4 py-1.5 rounded-full text-xs font-medium cursor-pointer transition disabled:opacity-45 disabled:cursor-not-allowed"
              style={{
                background: token.trim() ? 'var(--accent)' : 'var(--bg-elevated)',
                color: token.trim() ? 'var(--accent-contrast)' : 'var(--text-muted)',
              }}
            >
              {busy ? '正在校验...' : '继续'}
            </button>
            {configured && (
              <button
                type="button"
                onClick={() => {
                  setShowSetupForm(false);
                  setToken('');
                }}
                class="px-3 py-1.5 rounded-full text-xs cursor-pointer"
                style={{ color: 'var(--text-secondary)' }}
              >
                取消
              </button>
            )}
          </div>
        </form>
      )}

      {/* Step 2: Pairing Card (token verified, waiting for owner to link private chat) */}
      {configured && !linked && !showSetupForm && (
        <div
          class="p-4 rounded-2xl border space-y-3"
          style={{
            background: 'var(--bg-card)',
            borderColor: 'var(--border-strong)',
          }}
        >
          <div class="flex items-center justify-between gap-2">
            <div class="text-[13px] font-semibold">
              2. 绑定你的 Telegram 账号（@{view?.bot_username || 'Bot'}）
            </div>
            <span class="text-[11px] animate-pulse" style={{ color: 'var(--accent)' }}>
              等待接收配对消息...
            </span>
          </div>

          <p class="text-xs leading-relaxed" style={{ color: 'var(--text-secondary)' }}>
            点击下方按钮打开你的机器人并点「Start」，或在 Telegram 私聊中直接发送下方一次性配对指令，绑定成功后本页面会自动更新。
          </p>

          {view?.pairing_code && (
            <div
              class="flex items-center justify-between gap-2 px-3 py-2 rounded-xl border font-mono text-xs"
              style={{
                background: 'var(--bg-input)',
                borderColor: 'var(--border-subtle)',
              }}
            >
              <span>/start {view.pairing_code}</span>
              <button
                type="button"
                onClick={() => void copyPairingCommand()}
                class="px-2 py-0.5 rounded-lg text-[11px] cursor-pointer"
                style={{ background: 'var(--bg-elevated)', color: 'var(--text-primary)' }}
              >
                {copiedCode ? '已复制 ✓' : '复制指令'}
              </button>
            </div>
          )}

          <div class="flex flex-wrap items-center gap-2 pt-1">
            {view?.pairing_link && (
              <a
                href={view.pairing_link}
                target="_blank"
                rel="noopener noreferrer"
                class="inline-flex items-center gap-1.5 px-4 py-1.5 rounded-full text-xs font-medium"
                style={{ background: '#26A5E4', color: '#ffffff' }}
              >
                <span>在 Telegram 中打开 @{view.bot_username}</span>
                <svg width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2.2">
                  <path d="M18 13v6a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h6" />
                  <polyline points="15 3 21 3 21 9" />
                  <line x1="10" y1="14" x2="21" y2="3" />
                </svg>
              </a>
            )}
            <button
              type="button"
              disabled={busy}
              onClick={() => void onRegenerateCode()}
              class="px-3 py-1.5 rounded-full border text-xs cursor-pointer"
              style={{ borderColor: 'var(--border-strong)', color: 'var(--text-primary)' }}
            >
              刷新配对码
            </button>
            <button
              type="button"
              onClick={() => setShowSetupForm(true)}
              class="px-3 py-1.5 rounded-full text-xs cursor-pointer"
              style={{ color: 'var(--text-secondary)' }}
            >
              更换 Token
            </button>
            <button
              type="button"
              disabled={busy}
              onClick={() => void onDisconnect()}
              class="px-3 py-1.5 rounded-full text-xs cursor-pointer"
              style={{ color: 'var(--danger)' }}
            >
              取消配置
            </button>
          </div>
        </div>
      )}

      {/* Connected State Management Card */}
      {configured && linked && !showSetupForm && (
        <div
          class="p-4 rounded-2xl border space-y-3.5"
          style={{
            background: 'var(--bg-card)',
            borderColor: 'var(--border-subtle)',
          }}
        >
          <div class="grid grid-cols-1 sm:grid-cols-2 gap-3 text-xs">
            <div class="p-2.5 rounded-xl border" style={{ background: 'var(--bg-app)', borderColor: 'var(--border-subtle)' }}>
              <div class="text-[10px]" style={{ color: 'var(--text-muted)' }}>Telegram 机器人</div>
              <div class="font-medium mt-0.5">
                {view?.bot_name || 'Bot'}{' '}
                {view?.bot_username && (
                  <span class="font-mono" style={{ color: '#38bdf8' }}>
                    @{view.bot_username}
                  </span>
                )}
              </div>
            </div>

            <div class="p-2.5 rounded-xl border" style={{ background: 'var(--bg-app)', borderColor: 'var(--border-subtle)' }}>
              <div class="text-[10px]" style={{ color: 'var(--text-muted)' }}>已绑定主人账号（单人独占）</div>
              <div class="font-medium mt-0.5">
                {view?.linked_display_name || view?.linked_username || `Chat #${view?.linked_chat_id}`}
                {view?.linked_username && (
                  <span class="ml-1 font-mono text-[11px]" style={{ color: 'var(--text-secondary)' }}>
                    @{view.linked_username}
                  </span>
                )}
              </div>
              {view?.last_message_at && (
                <div class="text-[10px] mt-0.5" style={{ color: 'var(--text-muted)' }}>
                  最近交互：{formatDateTime(view.last_message_at)}
                </div>
              )}
            </div>
          </div>

          <div class="grid grid-cols-1 sm:grid-cols-2 gap-3">
            <div class="space-y-1">
              <label class="text-[11px]" style={{ color: 'var(--text-secondary)' }}>
                默认对话角色
              </label>
              <select
                value={view?.default_bot_id || defaultBotId}
                onChange={(e) => void onChangeDefaultBot((e.target as HTMLSelectElement).value)}
                class="w-full px-2.5 py-1.5 rounded-xl border text-xs outline-none"
                style={{
                  background: 'var(--bg-input)',
                  borderColor: 'var(--border-strong)',
                  color: 'var(--text-primary)',
                }}
              >
                {visibleBots.map((b) => (
                  <option key={b.id} value={b.id}>
                    {b.emoji} {b.name}
                  </option>
                ))}
              </select>
            </div>

            <div class="space-y-1">
              <label class="text-[11px]" style={{ color: 'var(--text-secondary)' }}>
                网络代理（可选）
              </label>
              <div class="flex gap-1.5">
                <input
                  type="text"
                  value={proxyUrl}
                  onInput={(e) => setProxyUrl((e.target as HTMLInputElement).value)}
                  placeholder="http://127.0.0.1:7890"
                  class="flex-1 min-w-0 px-2.5 py-1.5 rounded-xl border text-xs font-mono outline-none"
                  style={{
                    background: 'var(--bg-input)',
                    borderColor: 'var(--border-subtle)',
                    color: 'var(--text-primary)',
                  }}
                />
                <button
                  type="button"
                  disabled={busy}
                  onClick={() => void onSaveProxy()}
                  class="px-2.5 py-1.5 rounded-xl border text-xs shrink-0 cursor-pointer"
                  style={{ borderColor: 'var(--border-strong)' }}
                >
                  保存
                </button>
              </div>
            </div>
          </div>

          {view?.last_error && (
            <div
              class="p-2.5 rounded-xl border text-[11px]"
              style={{
                background: 'var(--danger-soft)',
                borderColor: 'var(--danger)',
                color: 'var(--danger)',
              }}
            >
              最近连接错误：{view.last_error}
            </div>
          )}

          <div
            class="p-2.5 rounded-xl border text-[11px] space-y-1"
            style={{
              background: 'var(--bg-app)',
              borderColor: 'var(--border-subtle)',
              color: 'var(--text-secondary)',
            }}
          >
            <div class="font-medium" style={{ color: 'var(--text-primary)' }}>
              Telegram 聊天快捷命令
            </div>
            <div>
              <code class="font-mono">/bots</code> 查看全部角色 ·{' '}
              <code class="font-mono">/use 名称</code> 切换对话角色 ·{' '}
              <code class="font-mono">/new</code> 开启新对话 · 支持直接发送图片和{' '}
              <code class="font-mono">@角色名</code>
            </div>
          </div>

          <div class="flex flex-wrap items-center justify-between gap-2 pt-1">
            <div class="flex flex-wrap items-center gap-2">
              <button
                type="button"
                disabled={busy}
                onClick={() => void onToggleEnabled()}
                class="px-3 py-1.5 rounded-xl border text-xs font-medium cursor-pointer"
                style={{
                  background: view?.enabled ? 'var(--bg-elevated)' : 'var(--accent)',
                  borderColor: 'var(--border-strong)',
                  color: view?.enabled ? 'var(--text-primary)' : 'var(--accent-contrast)',
                }}
              >
                {view?.enabled ? '暂停监听' : '恢复监听'}
              </button>
              <button
                type="button"
                disabled={busy}
                onClick={() => void onTestConnection()}
                class="px-3 py-1.5 rounded-xl border text-xs cursor-pointer"
                style={{ borderColor: 'var(--border-strong)' }}
              >
                发送测试消息
              </button>
              <button
                type="button"
                disabled={busy}
                onClick={() => void onRegenerateCode()}
                class="px-3 py-1.5 rounded-xl border text-xs cursor-pointer"
                style={{ borderColor: 'var(--border-subtle)', color: 'var(--text-secondary)' }}
              >
                重新配对账号
              </button>
              <button
                type="button"
                onClick={() => setShowSetupForm(true)}
                class="px-3 py-1.5 rounded-xl border text-xs cursor-pointer"
                style={{ borderColor: 'var(--border-subtle)', color: 'var(--text-secondary)' }}
              >
                更换 Token
              </button>
            </div>

            {confirmDisconnect ? (
              <div class="flex items-center gap-1.5">
                <button
                  type="button"
                  disabled={busy}
                  onClick={() => void onDisconnect()}
                  class="px-3 py-1.5 rounded-xl text-xs font-medium cursor-pointer"
                  style={{ background: 'var(--danger)', color: '#ffffff' }}
                >
                  确认断开
                </button>
                <button
                  type="button"
                  onClick={() => setConfirmDisconnect(false)}
                  class="px-2.5 py-1.5 rounded-xl border text-xs cursor-pointer"
                  style={{ borderColor: 'var(--border-strong)' }}
                >
                  取消
                </button>
              </div>
            ) : (
              <button
                type="button"
                onClick={() => setConfirmDisconnect(true)}
                class="px-3 py-1.5 rounded-xl text-xs cursor-pointer"
                style={{ color: 'var(--danger)' }}
              >
                断开连接
              </button>
            )}
          </div>
        </div>
      )}
    </div>
  );
}
