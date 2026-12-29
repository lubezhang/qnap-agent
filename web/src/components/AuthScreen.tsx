import { useState } from 'preact/hooks';
import { api, ApiError } from '../api/client';
import { authState, connectSse, loadBootstrap, showToast } from '../state/store';

export function AuthScreen() {
  const initialized = authState.value.initialized;
  const [pairingCode, setPairingCode] = useState('');
  const [password, setPassword] = useState('');
  const [confirmPassword, setConfirmPassword] = useState('');
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  async function onSubmit(e: Event) {
    e.preventDefault();
    setError(null);
    if (!initialized) {
      if (!pairingCode.trim()) {
        setError('请输入首次启动日志中打印的一次性配对码');
        return;
      }
      if (password.length < 8) {
        setError('管理员密码长度至少 8 位');
        return;
      }
      if (password !== confirmPassword) {
        setError('两次输入的密码不一致');
        return;
      }
    }

    setBusy(true);
    try {
      if (!initialized) {
        await api.pair(pairingCode.trim(), password);
        showToast('管理员初始化成功，配对码已立即作废');
      } else {
        await api.login(password);
      }
      authState.value = { checked: true, initialized: true, authenticated: true };
      await loadBootstrap();
      connectSse();
    } catch (err: any) {
      if (err instanceof ApiError && err.status === 429) {
        setError(err.message);
      } else {
        setError(err?.message || '验证失败');
      }
    } finally {
      setBusy(false);
    }
  }

  return (
    <div class="min-h-full flex items-center justify-center p-4" style={{ background: 'var(--bg-app)' }}>
      <div
        class="w-full max-w-md rounded-2xl p-6 shadow-2xl border"
        style={{ background: 'var(--bg-modal)', borderColor: 'var(--border-subtle)' }}
      >
        <div class="flex items-center gap-3 mb-5">
          <div
            class="w-11 h-11 rounded-xl flex items-center justify-center text-2xl"
            style={{ background: 'var(--accent-soft)' }}
          >
            🧭
          </div>
          <div>
            <h1 class="text-lg font-semibold">QnapAgent 家庭中枢</h1>
            <p class="text-xs" style={{ color: 'var(--text-secondary)' }}>
              {initialized ? '请输入管理员密码以进入工作台' : '首次启动安全配对与管理员初始化'}
            </p>
          </div>
        </div>

        {!initialized && (
          <div
            class="text-xs rounded-lg p-3 mb-4 leading-relaxed"
            style={{ background: 'var(--accent-soft)', color: 'var(--text-primary)' }}
          >
            请查看 QnapAgent 启动日志（<code>data/logs/service.log</code>）中的随机配对码
            （形如 <code>QNAP-XXXX-XXXX-XXXX</code>）。验证成功后配对码立即作废。
          </div>
        )}

        <form onSubmit={onSubmit} class="space-y-3.5">
          {!initialized && (
            <div>
              <label class="block text-xs mb-1" style={{ color: 'var(--text-secondary)' }}>
                一次性配对码
              </label>
              <input
                type="text"
                value={pairingCode}
                onInput={(e) => setPairingCode((e.target as HTMLInputElement).value)}
                placeholder="QNAP-XXXX-XXXX-XXXX"
                class="w-full px-3 py-2 rounded-lg border text-sm font-mono outline-none"
                style={{
                  background: 'var(--bg-input)',
                  borderColor: 'var(--border-strong)',
                  color: 'var(--text-primary)',
                }}
              />
            </div>
          )}

          <div>
            <label class="block text-xs mb-1" style={{ color: 'var(--text-secondary)' }}>
              {initialized ? '管理员密码' : '设置管理员密码（至少 8 位）'}
            </label>
            <input
              type="password"
              value={password}
              onInput={(e) => setPassword((e.target as HTMLInputElement).value)}
              placeholder="••••••••"
              class="w-full px-3 py-2 rounded-lg border text-sm outline-none"
              style={{
                background: 'var(--bg-input)',
                borderColor: 'var(--border-strong)',
                color: 'var(--text-primary)',
              }}
            />
          </div>

          {!initialized && (
            <div>
              <label class="block text-xs mb-1" style={{ color: 'var(--text-secondary)' }}>
                确认密码
              </label>
              <input
                type="password"
                value={confirmPassword}
                onInput={(e) => setConfirmPassword((e.target as HTMLInputElement).value)}
                placeholder="再次输入密码"
                class="w-full px-3 py-2 rounded-lg border text-sm outline-none"
                style={{
                  background: 'var(--bg-input)',
                  borderColor: 'var(--border-strong)',
                  color: 'var(--text-primary)',
                }}
              />
            </div>
          )}

          {error && (
            <div
              class="text-xs rounded-lg p-2.5 border"
              style={{
                background: 'var(--danger-soft)',
                borderColor: 'var(--danger)',
                color: 'var(--text-primary)',
              }}
            >
              {error}
            </div>
          )}

          <button
            type="submit"
            disabled={busy}
            class="w-full py-2.5 rounded-lg text-sm font-medium cursor-pointer transition opacity-95 hover:opacity-100 disabled:opacity-50"
            style={{ background: 'var(--accent)', color: 'var(--accent-contrast)' }}
          >
            {busy ? '正在验证...' : initialized ? '登录工作台' : '完成配对并进入'}
          </button>
        </form>
      </div>
    </div>
  );
}
