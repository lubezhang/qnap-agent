import { useEffect, useState } from 'preact/hooks';
import { api } from '../api/client';
import { showToast, usageRevision, usageStatus } from '../state/store';
import type {
  ModelPriceOverride,
  UsageBudgetConfig,
  UsageSummary,
} from '../types';

function formatTokens(n: number): string {
  if (!Number.isFinite(n) || n <= 0) return '0';
  if (n >= 1_000_000) return `${(n / 1_000_000).toFixed(2)}M`;
  if (n >= 1_000) return `${(n / 1_000).toFixed(1)}K`;
  return String(Math.round(n));
}

function formatUsd(v: number): string {
  if (!Number.isFinite(v) || v <= 0) return '$0.00';
  if (v >= 10) return `$${v.toFixed(2)}`;
  if (v >= 0.1) return `$${v.toFixed(3)}`;
  return `$${v.toFixed(4)}`;
}

function formatCny(usd: number, rate: number): string {
  const cny = usd * (rate || 7.25);
  if (!Number.isFinite(cny) || cny <= 0) return '¥0.00';
  if (cny >= 10) return `¥${cny.toFixed(2)}`;
  return `¥${cny.toFixed(3)}`;
}

function formatTimeShort(iso: string): string {
  try {
    const d = new Date(iso);
    return d.toLocaleString('zh-CN', {
      month: '2-digit',
      day: '2-digit',
      hour: '2-digit',
      minute: '2-digit',
      hour12: false,
    });
  } catch {
    return iso;
  }
}

function sourceLabel(src: string): string {
  switch (src) {
    case 'chat':
      return 'Web 对话';
    case 'telegram':
      return 'Telegram';
    case 'routine':
      return '定时任务';
    case 'delegation':
      return '角色协作';
    case 'quick_tags':
      return '快捷标签';
    case 'auto_router':
      return '智能路由';
    case 'memory_upkeep':
      return '后台记忆提炼';
    default:
      return src;
  }
}

function parseOptionalPositiveNumber(raw: string): number | null {
  const t = raw.trim();
  if (!t) return null;
  const n = Number(t);
  if (!Number.isFinite(n) || n <= 0) return null;
  return n;
}

function parseOptionalPositiveInt(raw: string): number | null {
  const n = parseOptionalPositiveNumber(raw);
  return n === null ? null : Math.floor(n);
}

export function UsageBudgetPanel() {
  const [days, setDays] = useState<number>(30);
  const [metric, setMetric] = useState<'cost' | 'tokens'>('cost');
  const [summary, setSummary] = useState<UsageSummary | null>(null);
  const [loading, setLoading] = useState(true);
  const [saving, setSaving] = useState(false);
  const [clearing, setClearing] = useState(false);
  const [hoveredDate, setHoveredDate] = useState<string | null>(null);

  // Budget form state
  const [enabled, setEnabled] = useState(true);
  const [dailyCost, setDailyCost] = useState('');
  const [monthlyCost, setMonthlyCost] = useState('');
  const [dailyTokens, setDailyTokens] = useState('');
  const [routineDailyCost, setRoutineDailyCost] = useState('');
  const [routineDailyCalls, setRoutineDailyCalls] = useState('');
  const [perTurnTokens, setPerTurnTokens] = useState('');
  const [warnPct, setWarnPct] = useState('80');
  const [cnyRate, setCnyRate] = useState('7.25');
  const [pauseBgOnWarn, setPauseBgOnWarn] = useState(true);
  const [priceOverrides, setPriceOverrides] = useState<ModelPriceOverride[]>([]);

  // New price override inputs
  const [newPattern, setNewPattern] = useState('');
  const [newInputPrice, setNewInputPrice] = useState('');
  const [newOutputPrice, setNewOutputPrice] = useState('');
  const [newCachedPrice, setNewCachedPrice] = useState('');

  function hydrateForm(cfg: UsageBudgetConfig) {
    setEnabled(cfg.enabled);
    setDailyCost(cfg.daily_cost_limit_usd != null ? String(cfg.daily_cost_limit_usd) : '');
    setMonthlyCost(cfg.monthly_cost_limit_usd != null ? String(cfg.monthly_cost_limit_usd) : '');
    setDailyTokens(cfg.daily_token_limit != null ? String(cfg.daily_token_limit) : '');
    setRoutineDailyCost(
      cfg.routine_daily_cost_limit_usd != null ? String(cfg.routine_daily_cost_limit_usd) : '',
    );
    setRoutineDailyCalls(
      cfg.routine_daily_call_limit != null ? String(cfg.routine_daily_call_limit) : '',
    );
    setPerTurnTokens(cfg.per_turn_max_tokens != null ? String(cfg.per_turn_max_tokens) : '');
    setWarnPct(String(Math.round((cfg.warn_ratio || 0.8) * 100)));
    setCnyRate(String(cfg.usd_to_cny_rate || 7.25));
    setPauseBgOnWarn(cfg.pause_background_on_warn);
    setPriceOverrides(cfg.price_overrides || []);
  }

  async function loadSummary(targetDays = days, syncForm = true) {
    try {
      const data = await api.getUsageSummary(targetDays);
      setSummary(data);
      usageStatus.value = data.status;
      if (syncForm) {
        hydrateForm(data.budget);
      }
    } catch (e: any) {
      showToast(e?.message || '读取用量统计失败', 'error');
    } finally {
      setLoading(false);
    }
  }

  useEffect(() => {
    setLoading(true);
    void loadSummary(days, true);
  }, [days]);

  // Live refresh numbers when SSE emits usage updates (keep user's unsaved form edits intact)
  const rev = usageRevision.value;
  useEffect(() => {
    if (rev > 0) {
      void loadSummary(days, false);
    }
  }, [rev]);

  function applyPreset(preset: 'light' | 'home' | 'monitor') {
    if (preset === 'light') {
      setEnabled(true);
      setDailyCost('1');
      setMonthlyCost('15');
      setDailyTokens('');
      setRoutineDailyCost('0.3');
      setRoutineDailyCalls('40');
      setPerTurnTokens('80000');
      setWarnPct('80');
      setPauseBgOnWarn(true);
      showToast('已填入「轻量防呆」推荐值，请点击下方「保存防烧钱配置」生效');
    } else if (preset === 'home') {
      setEnabled(true);
      setDailyCost('5');
      setMonthlyCost('60');
      setDailyTokens('');
      setRoutineDailyCost('1');
      setRoutineDailyCalls('120');
      setPerTurnTokens('150000');
      setWarnPct('80');
      setPauseBgOnWarn(true);
      showToast('已填入「常规家庭」推荐值，请点击下方「保存防烧钱配置」生效');
    } else {
      setEnabled(false);
      setDailyCost('');
      setMonthlyCost('');
      setDailyTokens('');
      setRoutineDailyCost('');
      setRoutineDailyCalls('');
      setPerTurnTokens('');
      showToast('已切为「仅统计不拦截」，请点击下方「保存防烧钱配置」生效');
    }
  }

  function onAddPriceOverride() {
    const pat = newPattern.trim();
    const inp = Number(newInputPrice);
    const outp = Number(newOutputPrice);
    const cached = newCachedPrice.trim() ? Number(newCachedPrice) : null;
    if (!pat) {
      showToast('请填写模型名称或关键字（如 deepseek-chat）', 'error');
      return;
    }
    if (!Number.isFinite(inp) || inp < 0 || !Number.isFinite(outp) || outp < 0) {
      showToast('输入/输出单价需为非负数字（美元 / 百万 Token）', 'error');
      return;
    }
    if (cached !== null && (!Number.isFinite(cached) || cached < 0)) {
      showToast('缓存输入单价需为非负数字', 'error');
      return;
    }
    const next = priceOverrides.filter(
      (p) => p.model_pattern.toLowerCase() !== pat.toLowerCase(),
    );
    next.push({
      model_pattern: pat,
      input_per_million: inp,
      output_per_million: outp,
      cached_input_per_million: cached,
    });
    setPriceOverrides(next);
    setNewPattern('');
    setNewInputPrice('');
    setNewOutputPrice('');
    setNewCachedPrice('');
  }

  async function onSaveBudget(e: Event) {
    e.preventDefault();
    if (saving) return;
    setSaving(true);
    try {
      const warnNum = Number(warnPct);
      const rateNum = Number(cnyRate);
      const payload: UsageBudgetConfig = {
        enabled,
        usd_to_cny_rate: Number.isFinite(rateNum) && rateNum > 0 ? rateNum : 7.25,
        daily_cost_limit_usd: parseOptionalPositiveNumber(dailyCost),
        monthly_cost_limit_usd: parseOptionalPositiveNumber(monthlyCost),
        daily_token_limit: parseOptionalPositiveInt(dailyTokens),
        routine_daily_cost_limit_usd: parseOptionalPositiveNumber(routineDailyCost),
        routine_daily_call_limit: parseOptionalPositiveInt(routineDailyCalls),
        per_turn_max_tokens: parseOptionalPositiveInt(perTurnTokens),
        warn_ratio:
          Number.isFinite(warnNum) && warnNum >= 10 && warnNum <= 99 ? warnNum / 100 : 0.8,
        pause_background_on_warn: pauseBgOnWarn,
        price_overrides: priceOverrides,
      };
      const res = await api.putUsageBudget(payload);
      usageStatus.value = res.status;
      hydrateForm(res.budget);
      await loadSummary(days, false);
      showToast('防烧钱预算配置已保存并立即生效');
    } catch (err: any) {
      showToast(err?.message || '保存预算配置失败', 'error');
    } finally {
      setSaving(false);
    }
  }

  async function onClearHistory() {
    if (clearing) return;
    if (!window.confirm('确认清空全部历史 Token 用量统计记录？（不影响聊天记录与记忆）')) {
      return;
    }
    setClearing(true);
    try {
      const res = await api.clearUsageHistory();
      showToast(`已清空 ${res.deleted} 条用量记录`);
      await loadSummary(days, false);
    } catch (err: any) {
      showToast(err?.message || '清空记录失败', 'error');
    } finally {
      setClearing(false);
    }
  }

  if (loading && !summary) {
    return (
      <div class="py-10 text-center" style={{ color: 'var(--text-secondary)' }}>
        正在加载 Token 用量与防烧钱统计…
      </div>
    );
  }

  const st = summary?.status;
  const rate = st?.usd_to_cny_rate || 7.25;
  const series = summary?.daily_series || [];
  const maxVal = Math.max(
    0.0001,
    ...series.map((d) => (metric === 'cost' ? d.cost_usd : d.total_tokens)),
  );
  const hoveredPoint = hoveredDate ? series.find((d) => d.date === hoveredDate) || null : null;

  const statusTone =
    st?.level === 'blocked'
      ? { bg: 'rgba(239, 68, 68, 0.12)', border: 'rgba(239, 68, 68, 0.35)', color: '#f87171', label: '已触发防烧钱熔断' }
      : st?.level === 'warning'
        ? { bg: 'rgba(245, 158, 11, 0.12)', border: 'rgba(245, 158, 11, 0.35)', color: 'var(--warn)', label: '预算即将触顶预警' }
        : { bg: 'var(--accent-soft)', border: 'var(--border-subtle)', color: 'var(--accent)', label: st?.enabled ? '预算守护运行中' : '仅统计（未启用拦截）' };

  return (
    <div class="space-y-4">
      {/* Top Status Banner */}
      <div
        class="p-3.5 rounded-xl border flex flex-wrap items-center justify-between gap-3"
        style={{ background: statusTone.bg, borderColor: statusTone.border }}
      >
        <div class="space-y-0.5 min-w-0">
          <div class="flex items-center gap-2">
            <span
              class="inline-block w-2 h-2 rounded-full shrink-0"
              style={{ background: statusTone.color }}
            />
            <span class="font-semibold text-[13px]" style={{ color: statusTone.color }}>
              {statusTone.label}
            </span>
          </div>
          <div class="text-[11px]" style={{ color: 'var(--text-secondary)' }}>
            {st?.message ||
              '实时记录每次 Web 对话、Telegram、定时任务、角色协作与快捷标签的模型消耗，达到上限前自动拦截，防止异常循环烧光 API 余额。'}
          </div>
        </div>
        <div class="flex items-center gap-1.5 shrink-0">
          {([7, 30, 90] as const).map((d) => (
            <button
              key={d}
              type="button"
              onClick={() => setDays(d)}
              class="px-2 py-1 rounded-lg border text-[11px] cursor-pointer"
              style={{
                background: days === d ? 'var(--bg-elevated)' : 'var(--bg-card)',
                borderColor: days === d ? 'var(--accent)' : 'var(--border-subtle)',
                color: days === d ? 'var(--accent)' : 'var(--text-secondary)',
              }}
            >
              {d}天
            </button>
          ))}
          <a
            href={api.getUsageExportUrl(days)}
            download={`qnap-agent-usage-${days}d.csv`}
            class="px-2.5 py-1 rounded-lg border text-[11px] no-underline"
            style={{
              background: 'var(--bg-card)',
              borderColor: 'var(--border-subtle)',
              color: 'var(--text-primary)',
            }}
          >
            导出 CSV
          </a>
        </div>
      </div>

      {/* KPI Summary Cards */}
      {summary && (
        <div class="grid grid-cols-2 sm:grid-cols-4 gap-2.5">
          <div
            class="p-3 rounded-xl border"
            style={{ background: 'var(--bg-card)', borderColor: 'var(--border-subtle)' }}
          >
            <div class="text-[11px]" style={{ color: 'var(--text-muted)' }}>
              今日预估费用
            </div>
            <div class="text-base font-semibold mt-0.5 font-mono">
              {formatUsd(summary.today.cost_usd)}
            </div>
            <div class="text-[11px] mt-0.5" style={{ color: 'var(--text-secondary)' }}>
              ≈ {formatCny(summary.today.cost_usd, rate)} · {summary.today.calls} 次
            </div>
          </div>

          <div
            class="p-3 rounded-xl border"
            style={{ background: 'var(--bg-card)', borderColor: 'var(--border-subtle)' }}
          >
            <div class="text-[11px]" style={{ color: 'var(--text-muted)' }}>
              今日 Token 消耗
            </div>
            <div class="text-base font-semibold mt-0.5 font-mono">
              {formatTokens(summary.today.total_tokens)}
            </div>
            <div class="text-[11px] mt-0.5" style={{ color: 'var(--text-secondary)' }}>
              入 {formatTokens(summary.today.input_tokens)} / 出{' '}
              {formatTokens(summary.today.output_tokens)}
            </div>
          </div>

          <div
            class="p-3 rounded-xl border"
            style={{ background: 'var(--bg-card)', borderColor: 'var(--border-subtle)' }}
          >
            <div class="text-[11px]" style={{ color: 'var(--text-muted)' }}>
              本月累计费用
            </div>
            <div class="text-base font-semibold mt-0.5 font-mono">
              {formatUsd(summary.this_month.cost_usd)}
            </div>
            <div class="text-[11px] mt-0.5" style={{ color: 'var(--text-secondary)' }}>
              ≈ {formatCny(summary.this_month.cost_usd, rate)} ·{' '}
              {formatTokens(summary.this_month.total_tokens)}
            </div>
          </div>

          <div
            class="p-3 rounded-xl border"
            style={{ background: 'var(--bg-card)', borderColor: 'var(--border-subtle)' }}
          >
            <div class="text-[11px]" style={{ color: 'var(--text-muted)' }}>
              定时任务今日
            </div>
            <div class="text-base font-semibold mt-0.5 font-mono">
              {formatUsd(summary.routine_today.cost_usd)}
            </div>
            <div class="text-[11px] mt-0.5" style={{ color: 'var(--text-secondary)' }}>
              {summary.routine_today.calls} 次调用 ·{' '}
              {formatTokens(summary.routine_today.total_tokens)}
            </div>
          </div>
        </div>
      )}

      {/* Active Budget Progress Bars */}
      {st && st.limits.length > 0 && (
        <div
          class="p-3.5 rounded-xl border space-y-2.5"
          style={{ background: 'var(--bg-card)', borderColor: 'var(--border-subtle)' }}
        >
          <div class="font-medium">当前限额进度</div>
          <div class="space-y-2">
            {st.limits.map((lim) => {
              const pct = Math.min(100, Math.round(lim.ratio * 100));
              const barColor =
                lim.status === 'blocked'
                  ? '#ef4444'
                  : lim.status === 'warning'
                    ? 'var(--warn)'
                    : 'var(--accent)';
              const fmtVal = (v: number) =>
                lim.unit === 'usd'
                  ? formatUsd(v)
                  : lim.unit === 'tokens'
                    ? formatTokens(v)
                    : `${Math.round(v)} 次`;
              return (
                <div key={lim.rule} class="space-y-1">
                  <div class="flex items-center justify-between text-[11px]">
                    <span>{lim.label}</span>
                    <span class="font-mono" style={{ color: 'var(--text-secondary)' }}>
                      {fmtVal(lim.current)} / {fmtVal(lim.limit)} ({Math.round(lim.ratio * 100)}%)
                    </span>
                  </div>
                  <div
                    class="h-1.5 rounded-full overflow-hidden"
                    style={{ background: 'var(--bg-elevated)' }}
                  >
                    <div
                      class="h-full rounded-full transition-all"
                      style={{ width: `${pct}%`, background: barColor }}
                    />
                  </div>
                </div>
              );
            })}
          </div>
        </div>
      )}

      {/* Daily Trend Bar Chart (Zero-dependency SVG) */}
      {summary && (
        <div
          class="p-3.5 rounded-xl border space-y-2.5"
          style={{ background: 'var(--bg-card)', borderColor: 'var(--border-subtle)' }}
        >
          <div class="flex items-center justify-between gap-2 flex-wrap">
            <div>
              <span class="font-medium">近 {days} 天消耗趋势</span>
              <span class="ml-2 text-[11px]" style={{ color: 'var(--text-muted)' }}>
                {hoveredPoint
                  ? `${hoveredPoint.date}：${formatUsd(hoveredPoint.cost_usd)} · ${formatTokens(hoveredPoint.total_tokens)} tokens · ${hoveredPoint.calls} 次`
                  : `合计 ${formatUsd(summary.period.cost_usd)} · ${formatTokens(summary.period.total_tokens)} tokens（缓存命中 ${formatTokens(summary.period.cached_input_tokens)}）`}
              </span>
            </div>
            <div class="flex items-center gap-1">
              <button
                type="button"
                onClick={() => setMetric('cost')}
                class="px-2 py-0.5 rounded-md text-[11px] cursor-pointer"
                style={{
                  background: metric === 'cost' ? 'var(--accent-soft)' : 'transparent',
                  color: metric === 'cost' ? 'var(--accent)' : 'var(--text-secondary)',
                }}
              >
                费用 USD
              </button>
              <button
                type="button"
                onClick={() => setMetric('tokens')}
                class="px-2 py-0.5 rounded-md text-[11px] cursor-pointer"
                style={{
                  background: metric === 'tokens' ? 'var(--accent-soft)' : 'transparent',
                  color: metric === 'tokens' ? 'var(--accent)' : 'var(--text-secondary)',
                }}
              >
                Token 数
              </button>
            </div>
          </div>

          <div class="h-24 flex items-end gap-[2px] pt-2">
            {series.map((pt) => {
              const raw = metric === 'cost' ? pt.cost_usd : pt.total_tokens;
              const hPct = raw > 0 ? Math.max(6, Math.round((raw / maxVal) * 100)) : 2;
              const active = hoveredDate === pt.date;
              return (
                <div
                  key={pt.date}
                  class="flex-1 h-full flex items-end cursor-pointer"
                  onMouseEnter={() => setHoveredDate(pt.date)}
                  onMouseLeave={() => setHoveredDate(null)}
                  title={`${pt.date}: ${formatUsd(pt.cost_usd)} / ${formatTokens(pt.total_tokens)} tokens (${pt.calls} 次)`}
                >
                  <div
                    class="w-full rounded-t-sm transition-all"
                    style={{
                      height: `${hPct}%`,
                      background:
                        raw > 0
                          ? active
                            ? 'var(--composer-send-default)'
                            : 'var(--accent)'
                          : 'var(--border-subtle)',
                      opacity: raw > 0 ? (active ? 1 : 0.78) : 0.35,
                    }}
                  />
                </div>
              );
            })}
          </div>
          {series.length > 1 && (
            <div
              class="flex items-center justify-between text-[10px] font-mono"
              style={{ color: 'var(--text-muted)' }}
            >
              <span>{series[0].date}</span>
              <span>{series[Math.floor(series.length / 2)].date}</span>
              <span>{series[series.length - 1].date}</span>
            </div>
          )}
        </div>
      )}

      {/* Breakdown Grid: By Bot / By Model / By Source */}
      {summary && (
        <div class="grid grid-cols-1 md:grid-cols-2 gap-3">
          {/* By Bot */}
          <div
            class="p-3.5 rounded-xl border space-y-2"
            style={{ background: 'var(--bg-card)', borderColor: 'var(--border-subtle)' }}
          >
            <div class="font-medium">按角色排行（近 {days} 天）</div>
            {summary.by_bot.length === 0 ? (
              <div class="text-[11px] py-3" style={{ color: 'var(--text-muted)' }}>
                暂无模型调用记录
              </div>
            ) : (
              <div class="space-y-2">
                {summary.by_bot.slice(0, 8).map((b) => {
                  const maxTok = Math.max(1, summary.by_bot[0]?.total_tokens || 1);
                  const w = Math.max(6, Math.round((b.total_tokens / maxTok) * 100));
                  return (
                    <div key={b.bot_id} class="space-y-1">
                      <div class="flex items-center justify-between gap-2 text-[11px]">
                        <span class="truncate">
                          {b.bot_emoji} {b.bot_name}
                        </span>
                        <span class="font-mono shrink-0" style={{ color: 'var(--text-secondary)' }}>
                          {formatUsd(b.cost_usd)} · {formatTokens(b.total_tokens)}
                        </span>
                      </div>
                      <div
                        class="h-1 rounded-full overflow-hidden"
                        style={{ background: 'var(--bg-elevated)' }}
                      >
                        <div
                          class="h-full rounded-full"
                          style={{ width: `${w}%`, background: 'var(--accent)' }}
                        />
                      </div>
                    </div>
                  );
                })}
              </div>
            )}
          </div>

          {/* By Model & Source */}
          <div
            class="p-3.5 rounded-xl border space-y-3"
            style={{ background: 'var(--bg-card)', borderColor: 'var(--border-subtle)' }}
          >
            <div class="space-y-1.5">
              <div class="font-medium">按模型分布</div>
              {summary.by_model.length === 0 ? (
                <div class="text-[11px]" style={{ color: 'var(--text-muted)' }}>
                  暂无模型记录
                </div>
              ) : (
                <div class="space-y-1.5">
                  {summary.by_model.slice(0, 5).map((m) => (
                    <div
                      key={`${m.provider_id}-${m.model}`}
                      class="flex items-center justify-between gap-2 text-[11px]"
                    >
                      <span class="truncate font-mono" title={`${m.provider_name} / ${m.model}`}>
                        {m.model}
                        {!m.priced && (
                          <span
                            class="ml-1 px-1 rounded text-[10px]"
                            style={{ background: 'var(--bg-elevated)', color: 'var(--text-muted)' }}
                            title="未匹配到内置单价，可在下方自定义模型单价"
                          >
                            未定价
                          </span>
                        )}
                      </span>
                      <span class="font-mono shrink-0" style={{ color: 'var(--text-secondary)' }}>
                        {formatUsd(m.cost_usd)} · {formatTokens(m.total_tokens)} ({m.calls}次)
                      </span>
                    </div>
                  ))}
                </div>
              )}
            </div>

            {summary.by_source.length > 0 && (
              <div
                class="pt-2.5 border-t space-y-1.5"
                style={{ borderColor: 'var(--border-subtle)' }}
              >
                <div class="font-medium">按来源拆分</div>
                <div class="flex flex-wrap gap-1.5">
                  {summary.by_source.map((s) => (
                    <span
                      key={s.source}
                      class="px-2 py-1 rounded-lg border text-[11px]"
                      style={{
                        background: 'var(--bg-elevated)',
                        borderColor: 'var(--border-subtle)',
                      }}
                    >
                      {s.label}：
                      <span class="font-mono">
                        {formatUsd(s.cost_usd)} / {formatTokens(s.total_tokens)}
                      </span>
                    </span>
                  ))}
                </div>
              </div>
            )}
          </div>
        </div>
      )}

      {/* Spend-Guard Budget Configuration Form */}
      <form
        onSubmit={onSaveBudget}
        class="p-3.5 rounded-xl border space-y-3"
        style={{ background: 'var(--bg-card)', borderColor: 'var(--border-subtle)' }}
      >
        <div class="flex flex-wrap items-center justify-between gap-2">
          <div>
            <div class="font-semibold text-[13px]">🛡️ 防烧钱上限与熔断保护</div>
            <div class="text-[11px] mt-0.5" style={{ color: 'var(--text-muted)' }}>
              留空表示不限制。触发硬上限后会在发往模型前立刻拦截，避免定时任务或工具死循环烧光 API 余额。
            </div>
          </div>
          <label class="inline-flex items-center gap-2 cursor-pointer select-none">
            <input
              type="checkbox"
              checked={enabled}
              onChange={(e) => setEnabled((e.target as HTMLInputElement).checked)}
            />
            <span class="font-medium">{enabled ? '已启用拦截' : '仅统计不拦截'}</span>
          </label>
        </div>

        {/* One-Click Presets */}
        <div class="flex flex-wrap items-center gap-1.5 text-[11px]">
          <span style={{ color: 'var(--text-muted)' }}>快捷推荐预设：</span>
          <button
            type="button"
            onClick={() => applyPreset('light')}
            class="px-2 py-1 rounded-lg border cursor-pointer hover:bg-[var(--bg-hover)]"
            style={{ borderColor: 'var(--border-subtle)' }}
          >
            轻量防呆（$1/日 · 定时 $0.3/日）
          </button>
          <button
            type="button"
            onClick={() => applyPreset('home')}
            class="px-2 py-1 rounded-lg border cursor-pointer hover:bg-[var(--bg-hover)]"
            style={{ borderColor: 'var(--border-subtle)' }}
          >
            常规家庭（$5/日 · 定时 $1/日）
          </button>
          <button
            type="button"
            onClick={() => applyPreset('monitor')}
            class="px-2 py-1 rounded-lg border cursor-pointer hover:bg-[var(--bg-hover)]"
            style={{ borderColor: 'var(--border-subtle)' }}
          >
            仅监控不拦截
          </button>
        </div>

        <div class="grid grid-cols-1 sm:grid-cols-3 gap-2.5">
          <label class="space-y-1">
            <span class="block text-[11px]" style={{ color: 'var(--text-secondary)' }}>
              每日总费用上限（USD）
            </span>
            <input
              type="number"
              step="0.01"
              min="0"
              placeholder="不限，例如 2.0"
              value={dailyCost}
              onInput={(e) => setDailyCost((e.target as HTMLInputElement).value)}
              class="w-full px-2.5 py-1.5 rounded-lg border font-mono"
              style={{
                background: 'var(--bg-input)',
                borderColor: 'var(--border-subtle)',
                color: 'var(--text-primary)',
              }}
            />
          </label>

          <label class="space-y-1">
            <span class="block text-[11px]" style={{ color: 'var(--text-secondary)' }}>
              每月总费用上限（USD）
            </span>
            <input
              type="number"
              step="0.1"
              min="0"
              placeholder="不限，例如 30"
              value={monthlyCost}
              onInput={(e) => setMonthlyCost((e.target as HTMLInputElement).value)}
              class="w-full px-2.5 py-1.5 rounded-lg border font-mono"
              style={{
                background: 'var(--bg-input)',
                borderColor: 'var(--border-subtle)',
                color: 'var(--text-primary)',
              }}
            />
          </label>

          <label class="space-y-1">
            <span class="block text-[11px]" style={{ color: 'var(--text-secondary)' }}>
              每日总 Token 上限
            </span>
            <input
              type="number"
              step="10000"
              min="0"
              placeholder="不限，例如 500000"
              value={dailyTokens}
              onInput={(e) => setDailyTokens((e.target as HTMLInputElement).value)}
              class="w-full px-2.5 py-1.5 rounded-lg border font-mono"
              style={{
                background: 'var(--bg-input)',
                borderColor: 'var(--border-subtle)',
                color: 'var(--text-primary)',
              }}
            />
          </label>

          <label class="space-y-1">
            <span class="block text-[11px]" style={{ color: 'var(--text-secondary)' }}>
              定时任务每日费用上限（USD）
            </span>
            <input
              type="number"
              step="0.01"
              min="0"
              placeholder="不限，例如 0.5"
              value={routineDailyCost}
              onInput={(e) => setRoutineDailyCost((e.target as HTMLInputElement).value)}
              class="w-full px-2.5 py-1.5 rounded-lg border font-mono"
              style={{
                background: 'var(--bg-input)',
                borderColor: 'var(--border-subtle)',
                color: 'var(--text-primary)',
              }}
            />
          </label>

          <label class="space-y-1">
            <span class="block text-[11px]" style={{ color: 'var(--text-secondary)' }}>
              定时任务每日调用次数上限
            </span>
            <input
              type="number"
              step="1"
              min="0"
              placeholder="不限，例如 60"
              value={routineDailyCalls}
              onInput={(e) => setRoutineDailyCalls((e.target as HTMLInputElement).value)}
              class="w-full px-2.5 py-1.5 rounded-lg border font-mono"
              style={{
                background: 'var(--bg-input)',
                borderColor: 'var(--border-subtle)',
                color: 'var(--text-primary)',
              }}
            />
          </label>

          <label class="space-y-1">
            <span class="block text-[11px]" style={{ color: 'var(--text-secondary)' }}>
              单轮对话最大 Token（防循环）
            </span>
            <input
              type="number"
              step="10000"
              min="0"
              placeholder="不限，例如 120000"
              value={perTurnTokens}
              onInput={(e) => setPerTurnTokens((e.target as HTMLInputElement).value)}
              class="w-full px-2.5 py-1.5 rounded-lg border font-mono"
              style={{
                background: 'var(--bg-input)',
                borderColor: 'var(--border-subtle)',
                color: 'var(--text-primary)',
              }}
            />
          </label>
        </div>

        <div class="grid grid-cols-1 sm:grid-cols-3 gap-2.5 items-end">
          <label class="space-y-1">
            <span class="block text-[11px]" style={{ color: 'var(--text-secondary)' }}>
              预警线百分比（10–99%）
            </span>
            <input
              type="number"
              min="10"
              max="99"
              value={warnPct}
              onInput={(e) => setWarnPct((e.target as HTMLInputElement).value)}
              class="w-full px-2.5 py-1.5 rounded-lg border font-mono"
              style={{
                background: 'var(--bg-input)',
                borderColor: 'var(--border-subtle)',
                color: 'var(--text-primary)',
              }}
            />
          </label>

          <label class="space-y-1">
            <span class="block text-[11px]" style={{ color: 'var(--text-secondary)' }}>
              USD → CNY 参考汇率
            </span>
            <input
              type="number"
              step="0.01"
              min="0.1"
              value={cnyRate}
              onInput={(e) => setCnyRate((e.target as HTMLInputElement).value)}
              class="w-full px-2.5 py-1.5 rounded-lg border font-mono"
              style={{
                background: 'var(--bg-input)',
                borderColor: 'var(--border-subtle)',
                color: 'var(--text-primary)',
              }}
            />
          </label>

          <label class="inline-flex items-center gap-2 py-1.5 cursor-pointer select-none">
            <input
              type="checkbox"
              checked={pauseBgOnWarn}
              onChange={(e) => setPauseBgOnWarn((e.target as HTMLInputElement).checked)}
            />
            <span class="text-[11px]">达预警线时暂停后台快捷标签总结</span>
          </label>
        </div>

        {/* Custom Model Price Overrides */}
        <div
          class="pt-3 border-t space-y-2"
          style={{ borderColor: 'var(--border-subtle)' }}
        >
          <div class="font-medium">自定义模型单价覆盖（可选，美元 / 百万 Token）</div>
          <div class="text-[11px]" style={{ color: 'var(--text-muted)' }}>
            已内置 GPT / Claude / DeepSeek / Gemini / Qwen / GLM 等参考价（本机/局域网模型默认 $0）。中转站或小众模型可在此覆盖。
          </div>

          {priceOverrides.length > 0 && (
            <div class="space-y-1">
              {priceOverrides.map((ov) => (
                <div
                  key={ov.model_pattern}
                  class="flex items-center justify-between gap-2 px-2.5 py-1.5 rounded-lg border text-[11px]"
                  style={{
                    background: 'var(--bg-elevated)',
                    borderColor: 'var(--border-subtle)',
                  }}
                >
                  <span class="font-mono truncate">{ov.model_pattern}</span>
                  <span class="font-mono shrink-0" style={{ color: 'var(--text-secondary)' }}>
                    输入 ${ov.input_per_million}/M · 输出 ${ov.output_per_million}/M
                    {ov.cached_input_per_million != null
                      ? ` · 缓存 $${ov.cached_input_per_million}/M`
                      : ''}
                  </span>
                  <button
                    type="button"
                    onClick={() =>
                      setPriceOverrides(
                        priceOverrides.filter((p) => p.model_pattern !== ov.model_pattern),
                      )
                    }
                    class="text-[11px] cursor-pointer shrink-0"
                    style={{ color: '#f87171' }}
                  >
                    删除
                  </button>
                </div>
              ))}
            </div>
          )}

          <div class="grid grid-cols-2 sm:grid-cols-5 gap-1.5">
            <input
              type="text"
              placeholder="模型名/前缀"
              value={newPattern}
              onInput={(e) => setNewPattern((e.target as HTMLInputElement).value)}
              class="px-2 py-1.5 rounded-lg border text-[11px] font-mono col-span-2 sm:col-span-1"
              style={{
                background: 'var(--bg-input)',
                borderColor: 'var(--border-subtle)',
                color: 'var(--text-primary)',
              }}
            />
            <input
              type="number"
              step="0.01"
              min="0"
              placeholder="输入 $/M"
              value={newInputPrice}
              onInput={(e) => setNewInputPrice((e.target as HTMLInputElement).value)}
              class="px-2 py-1.5 rounded-lg border text-[11px] font-mono"
              style={{
                background: 'var(--bg-input)',
                borderColor: 'var(--border-subtle)',
                color: 'var(--text-primary)',
              }}
            />
            <input
              type="number"
              step="0.01"
              min="0"
              placeholder="输出 $/M"
              value={newOutputPrice}
              onInput={(e) => setNewOutputPrice((e.target as HTMLInputElement).value)}
              class="px-2 py-1.5 rounded-lg border text-[11px] font-mono"
              style={{
                background: 'var(--bg-input)',
                borderColor: 'var(--border-subtle)',
                color: 'var(--text-primary)',
              }}
            />
            <input
              type="number"
              step="0.01"
              min="0"
              placeholder="缓存 $/M (选填)"
              value={newCachedPrice}
              onInput={(e) => setNewCachedPrice((e.target as HTMLInputElement).value)}
              class="px-2 py-1.5 rounded-lg border text-[11px] font-mono"
              style={{
                background: 'var(--bg-input)',
                borderColor: 'var(--border-subtle)',
                color: 'var(--text-primary)',
              }}
            />
            <button
              type="button"
              onClick={onAddPriceOverride}
              class="px-2.5 py-1.5 rounded-lg border text-[11px] cursor-pointer hover:bg-[var(--bg-hover)]"
              style={{ borderColor: 'var(--border-strong)' }}
            >
              + 添加单价
            </button>
          </div>
        </div>

        <div class="flex items-center justify-between gap-2 pt-2">
          <button
            type="button"
            disabled={clearing}
            onClick={() => void onClearHistory()}
            class="px-3 py-1.5 rounded-lg border text-[11px] cursor-pointer disabled:opacity-50"
            style={{
              borderColor: 'var(--border-subtle)',
              color: 'var(--text-secondary)',
            }}
          >
            {clearing ? '清空中…' : '清空历史统计'}
          </button>
          <button
            type="submit"
            disabled={saving}
            class="px-4 py-1.5 rounded-lg text-xs font-medium cursor-pointer disabled:opacity-50"
            style={{
              background: 'var(--accent)',
              color: '#061512',
            }}
          >
            {saving ? '保存中…' : '保存防烧钱配置'}
          </button>
        </div>
      </form>

      {/* Recent Usage Events */}
      {summary && summary.recent_events.length > 0 && (
        <div
          class="p-3.5 rounded-xl border space-y-2"
          style={{ background: 'var(--bg-card)', borderColor: 'var(--border-subtle)' }}
        >
          <div class="font-medium">最近调用明细（最多 50 条）</div>
          <div class="overflow-x-auto">
            <table class="w-full text-left text-[11px] border-collapse">
              <thead>
                <tr
                  class="border-b"
                  style={{ borderColor: 'var(--border-subtle)', color: 'var(--text-muted)' }}
                >
                  <th class="py-1.5 pr-2 font-medium">时间</th>
                  <th class="py-1.5 pr-2 font-medium">来源</th>
                  <th class="py-1.5 pr-2 font-medium">模型</th>
                  <th class="py-1.5 pr-2 font-medium text-right">输入/输出</th>
                  <th class="py-1.5 font-medium text-right">费用</th>
                </tr>
              </thead>
              <tbody>
                {summary.recent_events.slice(0, 20).map((ev) => (
                  <tr
                    key={ev.id}
                    class="border-b last:border-b-0"
                    style={{ borderColor: 'var(--border-subtle)' }}
                  >
                    <td class="py-1.5 pr-2 font-mono whitespace-nowrap" style={{ color: 'var(--text-secondary)' }}>
                      {formatTimeShort(ev.created_at)}
                    </td>
                    <td class="py-1.5 pr-2 whitespace-nowrap">{sourceLabel(ev.source)}</td>
                    <td class="py-1.5 pr-2 font-mono max-w-[160px] truncate" title={ev.model}>
                      {ev.model}
                    </td>
                    <td class="py-1.5 pr-2 font-mono text-right whitespace-nowrap">
                      {formatTokens(ev.input_tokens)} / {formatTokens(ev.output_tokens)}
                      {ev.estimated && (
                        <span
                          class="ml-1 px-1 rounded text-[10px]"
                          style={{ background: 'var(--bg-elevated)', color: 'var(--text-muted)' }}
                          title="上游未返回精确 usage，已按文本长度本地估算"
                        >
                          估
                        </span>
                      )}
                    </td>
                    <td class="py-1.5 font-mono text-right whitespace-nowrap">
                      {formatUsd(ev.cost_usd)}
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        </div>
      )}
    </div>
  );
}
