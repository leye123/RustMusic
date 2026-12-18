<script lang="ts">
  import { onMount, onDestroy } from 'svelte';
  import {
    ShieldAlert,
    QrCode,
    LogOut,
    RefreshCw,
    CheckCircle2,
    XCircle,
    CloudDownload,
  } from '@lucide/svelte';
  import {
    authApi,
    neteaseAuthApi,
    type LoginSession,
    type QrCodeInfo,
    type QrCodeState,
  } from '../services/auth';
  import { providerApi } from '../services/provider';

  interface Props {
    provider?: 'kugou' | 'netease';
  }
  let { provider = 'kugou' }: Props = $props();

  const isNetease = $derived(provider === 'netease');
  const brandName = $derived(isNetease ? '网易云音乐' : '酷狗音乐');
  const appName = $derived(isNetease ? '网易云音乐手机 App' : '酷狗手机 App');
  const eventName = $derived(isNetease ? 'netease-session-changed' : 'kugou-session-changed');
  const api = $derived(isNetease ? neteaseAuthApi : authApi);

  let enabled = $state(false);
  let session = $state<LoginSession | null>(null);
  let vipType = $state<number | null>(null);
  let loading = $state(true);
  let pending = $state(false);
  let syncing = $state(false);
  let message = $state<{ kind: 'ok' | 'err'; text: string } | null>(null);

  // ---- 二维码登录状态（酷狗与网易云统一仅支持扫码登录） ----
  let qrInfo = $state<QrCodeInfo | null>(null);
  let qrState = $state<QrCodeState | null>(null);
  let qrPollTimer: ReturnType<typeof setInterval> | null = null;

  function stopQrPolling() {
    if (qrPollTimer) {
      clearInterval(qrPollTimer);
      qrPollTimer = null;
    }
  }
  onDestroy(stopQrPolling);

  function notifySessionChanged() {
    window.dispatchEvent(new CustomEvent(eventName));
  }

  async function syncCurrentProvider() {
    return isNetease ? providerApi.syncNetease() : providerApi.syncKugou();
  }

  async function startQrLogin() {
    stopQrPolling();
    pending = true;
    message = null;
    qrState = null;
    try {
      qrInfo = await api.qrGetCode();
      qrState = 'waiting';
      message = { kind: 'ok', text: `二维码已生成，请使用${appName}扫码并确认登录` };
      const pollMs = isNetease ? 2500 : 3000;
      qrPollTimer = setInterval(async () => {
        if (!qrInfo) return;
        try {
          const r = await api.qrCheckState(qrInfo);
          qrState = r.state;
          if (r.state === 'confirmed') {
            stopQrPolling();
            const label = r.loginResult?.userName || r.loginResult?.userId || '';
            vipType = r.loginResult?.vipType ?? null;
            message = { kind: 'ok', text: `扫码登录成功：${label}，正在同步云端收藏与歌单…` };
            try {
              const st = await api.getSessionStatus();
              if (st.loggedIn) {
                session = { userId: st.userId ?? 0, userName: st.userName ?? '' };
                vipType = st.vipType ?? vipType;
              }
              const rep = await syncCurrentProvider();
              const favs = await providerApi.remoteFavorites(provider);
              message = {
                kind: 'ok',
                text: `扫码登录成功：${session?.userName || label}；已同步云端收藏 ${favs.length} 首（新增 ${rep.added} · 更新 ${rep.updated}）`,
              };
            } catch (e) {
              session = await api.getSession().catch(() => session);
              message = {
                kind: 'ok',
                text: `扫码登录成功：${session?.userName || label}；云端数据同步失败：${extractError(e)}。可稍后点「同步收藏」重试`,
              };
            }
            notifySessionChanged();
          } else if (r.state === 'expired') {
            stopQrPolling();
            message = { kind: 'err', text: '二维码已过期，请点击刷新重新获取' };
          } else if (r.state === 'error') {
            stopQrPolling();
            message = { kind: 'err', text: r.message ?? '二维码状态查询失败，请刷新重试' };
          } else if (r.state === 'scanned') {
            message = { kind: 'ok', text: r.message ?? `已扫码，请在${appName}上确认登录` };
          }
        } catch {
          // 单次轮询网络抖动不中断，继续下一次轮询
        }
      }, pollMs);
    } catch (e) {
      message = { kind: 'err', text: extractError(e) };
    } finally {
      pending = false;
    }
  }

  async function load() {
    loading = true;
    try {
      enabled = await api.isCommunityLoginEnabled();
      session = await api.getSession();
      if (session) {
        message = { kind: 'ok', text: '已恢复上次登录会话' };
      }
    } catch (e) {
      message = { kind: 'err', text: extractError(e) };
    } finally {
      loading = false;
    }
  }

  async function toggleEnabled() {
    pending = true;
    try {
      await api.setCommunityLoginEnabled(!enabled);
      enabled = !enabled;
      if (!enabled) {
        session = null;
        vipType = null;
        stopQrPolling();
        qrInfo = null;
        qrState = null;
      }
      message = enabled
        ? { kind: 'ok', text: `已启用${brandName}扫码登录（社区直连协议，风险自负）` }
        : { kind: 'ok', text: `已关闭${brandName}扫码登录，并清除本地会话` };
    } catch (e) {
      message = { kind: 'err', text: String(e) };
    } finally {
      pending = false;
      notifySessionChanged();
    }
  }

  async function doRefresh() {
    pending = true;
    try {
      const st = await api.getSessionStatus();
      if (!st.loggedIn) {
        session = null;
        vipType = null;
        message = { kind: 'err', text: st.message ?? '本地登录凭据已丢失，请重新扫码登录' };
        return;
      }
      session = {
        userId: st.userId ?? session?.userId ?? 0,
        userName: st.userName ?? session?.userName ?? '',
      };
      vipType = st.vipType ?? null;
      if (st.valid) {
        const vipLabel = st.vipType && st.vipType > 0 ? (isNetease ? ' · 黑胶 VIP' : ` · VIP${st.vipType}`) : '';
        message = {
          kind: 'ok',
          text: `登录有效：${session.userName || session.userId}${vipLabel}`,
        };
      } else {
        message = { kind: 'err', text: st.message ?? '登录态校验未通过，本地凭据已保留' };
      }
    } catch (e) {
      message = { kind: 'err', text: extractError(e) };
    } finally {
      pending = false;
    }
  }

  async function doSync() {
    syncing = true;
    try {
      const rep = await syncCurrentProvider();
      const favs = await providerApi.remoteFavorites(provider);
      message = {
        kind: 'ok',
        text: `同步完成：云端收藏 ${favs.length} 首（新增 ${rep.added} · 更新 ${rep.updated}）`,
      };
    } catch (e) {
      message = { kind: 'err', text: `同步失败：${extractError(e)}` };
    } finally {
      syncing = false;
      notifySessionChanged();
    }
  }

  async function doLogout() {
    pending = true;
    try {
      await api.logout();
      session = null;
      vipType = null;
      qrInfo = null;
      qrState = null;
      stopQrPolling();
      message = { kind: 'ok', text: '已退出登录' };
    } catch (e) {
      message = { kind: 'err', text: extractError(e) };
    } finally {
      pending = false;
      notifySessionChanged();
    }
  }

  function extractError(e: unknown): string {
    if (e && typeof e === 'object') {
      const obj = e as { message?: string; code?: string };
      return obj.message || obj.code || String(e);
    }
    return String(e);
  }

  onMount(load);
</script>

<div class="login-panel">
  <div class="risk-banner">
    <ShieldAlert size={18} />
    <div>
      <p class="risk-title">{brandName}原生直连 · 二维码扫码登录</p>
      <p class="risk-desc">
        本客户端采用纯 Rust 原生直连社区协议，仅通过手机 App 扫码授权，无需输入账号密码或短信验证码。
        登录凭据经 Windows DPAPI 本地加密保存，绝不写入数据库或上传至任何第三方服务器。
      </p>
    </div>
  </div>

  <div class="optin-row">
    <span>启用{brandName}扫码登录</span>
    <button
      class="switch"
      class:on={enabled}
      onclick={toggleEnabled}
      disabled={pending}
      role="switch"
      aria-checked={enabled}
      aria-label={`启用或关闭${brandName}扫码登录`}
    >
      <span class="knob"></span>
    </button>
  </div>

  {#if message}
    <div class="msg" class:err={message.kind === 'err'}>
      {#if message.kind === 'ok'}<CheckCircle2 size={15} />{:else}<XCircle size={15} />{/if}
      <span>{message.text}</span>
    </div>
  {/if}

  {#if session}
    <div class="session">
      <div>
        <p class="session-title">
          已登录：{session.userName || session.userId}
          {#if vipType && vipType > 0}
            <span class="vip-pill">{isNetease ? '黑胶 VIP' : `VIP ${vipType}`}</span>
          {/if}
        </p>
        <p class="muted">用户 ID：{session.userId}</p>
      </div>
      <div class="btn-row">
        <button class="btn primary" onclick={doSync} disabled={pending || syncing}>
          <CloudDownload size={14} /> {syncing ? '正在同步…' : '同步收藏'}
        </button>
        <button class="btn" onclick={doRefresh} disabled={pending || syncing}>
          <RefreshCw size={14} /> 刷新
        </button>
        <button class="btn" onclick={doLogout} disabled={pending || syncing}>
          <LogOut size={14} /> 退出
        </button>
      </div>
    </div>
  {:else if enabled && !loading}
    <div class="qr-panel">
      <p class="hint">请使用{appName}扫一扫下方二维码并确认登录。</p>
      {#if qrInfo?.qrImg}
        <div class="qr-image">
          <img src={qrInfo.qrImg} alt={`${brandName}登录二维码`} />
          {#if qrState === 'expired'}
            <div class="qr-overlay">二维码已过期</div>
          {/if}
        </div>
      {:else}
        <div class="qr-placeholder"><QrCode size={48} /></div>
      {/if}
      <p class="qr-status">
        {#if qrState === 'waiting'}等待扫码…
        {:else if qrState === 'scanned'}已扫码，请在手机上确认登录
        {:else if qrState === 'confirmed'}登录成功
        {:else if qrState === 'expired'}二维码已过期，请重新生成
        {:else}点击下方按钮生成二维码{/if}
      </p>
      <div class="btn-row">
        <button class="btn primary" onclick={startQrLogin} disabled={pending}>
          <RefreshCw size={14} /> {qrInfo ? '刷新二维码' : '生成二维码'}
        </button>
        {#if qrInfo}
          <button
            class="btn"
            onclick={() => {
              stopQrPolling();
              qrInfo = null;
              qrState = null;
            }}
          >
            清除
          </button>
        {/if}
      </div>
    </div>
  {:else if !loading}
    <p class="muted disabled-hint">扫码登录当前已关闭。开启上方开关后即可生成二维码扫码登录。</p>
  {/if}
</div>

<style>
  .login-panel {
    display: flex;
    flex-direction: column;
    gap: 14px;
  }
  .risk-banner {
    display: flex;
    gap: 10px;
    padding: 12px 14px;
    border-radius: var(--r-md);
    border: 1px solid var(--warning-border);
    background: var(--warning-soft);
    color: var(--warning-text);
  }
  .risk-banner :global(svg) {
    flex-shrink: 0;
    margin-top: 2px;
  }
  .risk-title {
    margin: 0 0 4px;
    font-weight: 600;
    font-size: 13px;
  }
  .risk-desc {
    margin: 0;
    font-size: 11.5px;
    line-height: 1.65;
  }
  .optin-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    font-size: 13px;
    font-weight: 500;
    padding: 2px 0;
  }
  .switch {
    width: 42px;
    height: 24px;
    border-radius: var(--r-full);
    border: 1px solid var(--border);
    background: var(--panel-hover);
    position: relative;
    cursor: pointer;
    transition: background var(--t-base) var(--ease), border-color var(--t-base) var(--ease);
  }
  .switch.on {
    background: var(--accent);
    border-color: transparent;
  }
  .switch .knob {
    position: absolute;
    top: 3px;
    left: 3px;
    width: 16px;
    height: 16px;
    border-radius: 50%;
    background: #ffffff;
    box-shadow: 0 1px 3px rgba(0, 0, 0, 0.28);
    transition: transform var(--t-base) var(--ease);
  }
  .switch.on .knob {
    transform: translateX(18px);
  }
  .msg {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 9px 12px;
    border-radius: var(--r-md);
    border: 1px solid var(--success-border);
    font-size: 12px;
    line-height: 1.5;
    background: var(--success-soft);
    color: var(--success-text);
  }
  .msg.err {
    border-color: var(--danger-border);
    background: var(--danger-soft);
    color: var(--danger-text);
  }
  .msg :global(svg) {
    flex-shrink: 0;
  }
  .session {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    padding: 14px;
    border: 1px solid var(--border-soft);
    border-radius: var(--r-md);
    background: var(--bg);
    flex-wrap: wrap;
  }
  .session-title {
    margin: 0 0 4px;
    font-size: 13.5px;
    font-weight: 600;
    display: flex;
    align-items: center;
    gap: 8px;
  }
  .vip-pill {
    padding: 1px 7px;
    border-radius: var(--r-full);
    background: var(--warning-soft);
    border: 1px solid var(--warning-border);
    color: var(--warning-text);
    font-size: 10.5px;
    font-weight: 650;
  }
  .muted {
    color: var(--text-muted);
    font-size: 11.5px;
    margin: 0;
  }
  .btn-row {
    display: flex;
    gap: 8px;
    flex-wrap: wrap;
  }
  .hint {
    margin: 0;
    font-size: 12px;
    color: var(--text-muted);
    line-height: 1.5;
  }
  .qr-panel {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 12px;
    padding: 12px 0 6px;
  }
  .qr-image {
    position: relative;
    width: 188px;
    height: 188px;
    padding: 10px;
    background: #ffffff;
    border-radius: var(--r-md);
    border: 1px solid var(--border);
    box-shadow: var(--shadow-sm);
  }
  .qr-image img {
    width: 100%;
    height: 100%;
    display: block;
  }
  .qr-overlay {
    position: absolute;
    inset: 0;
    display: grid;
    place-items: center;
    background: rgba(255, 255, 255, 0.92);
    color: #b91c1c;
    font-size: 12.5px;
    font-weight: 600;
    border-radius: var(--r-md);
  }
  .qr-placeholder {
    width: 188px;
    height: 188px;
    display: grid;
    place-items: center;
    border: 1px dashed var(--border);
    border-radius: var(--r-md);
    background: var(--bg);
    color: var(--text-faint);
  }
  .qr-status {
    margin: 0;
    font-size: 12.5px;
    color: var(--text-muted);
  }
  .disabled-hint {
    padding: 8px 0;
  }
</style>
