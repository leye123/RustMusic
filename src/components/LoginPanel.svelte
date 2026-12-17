<script lang="ts">
  import { onMount, onDestroy } from 'svelte';
  import { ShieldAlert, Smartphone, KeyRound, QrCode, LogOut, Send, RefreshCw, CheckCircle2, XCircle, CloudDownload } from '@lucide/svelte';
  import { authApi, type LoginSession, type CaptchaResult, type LoginResult, type QrCodeInfo, type QrCodeState } from '../services/auth';
  import { providerApi } from '../services/provider';

  let enabled = $state(false);
  let session = $state<LoginSession | null>(null);
  let loading = $state(true);
  let pending = $state(false);
  let syncing = $state(false);
  let message = $state<{ kind: 'ok' | 'err'; text: string } | null>(null);

  let mode = $state<'qr' | 'captcha' | 'password'>('qr');
  let phone = $state('');
  let captcha = $state('');
  let username = $state('');
  let password = $state('');
  let captchaSent = $state(false);

  // ---- 二维码登录状态 ----
  let qrInfo = $state<QrCodeInfo | null>(null);
  let qrState = $state<QrCodeState | null>(null);
  let qrPollTimer: ReturnType<typeof setInterval> | null = null;

  function stopQrPolling() {
    if (qrPollTimer) { clearInterval(qrPollTimer); qrPollTimer = null; }
  }
  onDestroy(stopQrPolling);

  /** 通知其他页面（酷狗页）刷新登录态与云端数据 */
  function notifySessionChanged() {
    window.dispatchEvent(new CustomEvent('kugou-session-changed'));
  }

  async function startQrLogin() {
    stopQrPolling();
    pending = true;
    message = null;
    qrState = null;
    try {
      qrInfo = await authApi.qrGetCode();
      qrState = 'waiting';
      message = { kind: 'ok', text: '二维码已生成，请用酷狗手机 App 扫码登录' };
      // 每 3 秒轮询扫码状态（对齐参考实现 interval=3s）
      qrPollTimer = setInterval(async () => {
        if (!qrInfo) return;
        try {
          const r = await authApi.qrCheckState(qrInfo);
          qrState = r.state;
          if (r.state === 'confirmed') {
            stopQrPolling();
            const label = r.loginResult?.userName || r.loginResult?.userId || '';
            message = { kind: 'ok', text: `扫码登录成功：${label}，正在同步云端收藏…` };
            // 补全资料（二维码响应可能不含 userid/昵称），并按登录态自动同步收藏
            try {
              const st = await authApi.getSessionStatus();
              if (st.loggedIn) {
                session = { userId: st.userId ?? 0, userName: st.userName ?? '' };
              }
              const rep = await providerApi.syncKugou();
              const favs = await providerApi.remoteFavorites('kugou');
              message = {
                kind: 'ok',
                text: `扫码登录成功：${session?.userName || label}；已同步云端收藏 ${favs.length} 首（新增 ${rep.added} · 更新 ${rep.updated}）`,
              };
            } catch (e) {
              session = await authApi.getSession().catch(() => session);
              message = {
                kind: 'ok',
                text: `扫码登录成功：${session?.userName || label}；但云端数据同步失败：${extractError(e)}。可在"我的收藏"页点同步重试`,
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
            message = { kind: 'ok', text: '已扫码，请在手机上确认登录' };
          }
        } catch (e) {
          // 单次轮询失败不中断，继续尝试
        }
      }, 3000);
    } catch (e) {
      message = { kind: 'err', text: extractError(e) };
    } finally {
      pending = false;
    }
  }

  async function load() {
    loading = true;
    try {
      enabled = await authApi.isCommunityLoginEnabled();
      session = await authApi.getSession();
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
      await authApi.setCommunityLoginEnabled(!enabled);
      enabled = !enabled;
      if (!enabled) session = null;
      message = enabled
        ? { kind: 'ok', text: '已启用社区接口登录（非官方授权，风险自负）' }
        : { kind: 'ok', text: '已关闭社区接口登录，并清除本地会话' };
    } catch (e) {
      message = { kind: 'err', text: String(e) };
    } finally {
      pending = false;
      notifySessionChanged();
    }
  }

  async function doSendCaptcha() {
    pending = true;
    message = null;
    try {
      const r: CaptchaResult = await authApi.sendCaptcha(phone.trim());
      if (r.success) {
        captchaSent = true;
        message = { kind: 'ok', text: '验证码已发送' };
      } else {
        message = { kind: 'err', text: r.message ?? '验证码发送失败' };
      }
    } catch (e) {
      message = { kind: 'err', text: extractError(e) };
    } finally {
      pending = false;
    }
  }

  function applyLoginResult(r: LoginResult) {
    if (r.success) {
      message = {
        kind: 'ok',
        text: `登录成功：${r.userName || r.userId}${r.vipType ? ` · VIP${r.vipType}` : ''}，正在同步云端收藏…`,
      };
      // token 不返回前端，只刷新会话摘要；随后自动拉一次云端收藏/歌单
      authApi.getSession().then(async (s) => {
        session = s;
        notifySessionChanged();
        try {
          const rep = await providerApi.syncKugou();
          const favs = await providerApi.remoteFavorites('kugou');
          message = {
            kind: 'ok',
            text: `登录成功：${session?.userName || r.userId}；已同步云端收藏 ${favs.length} 首（新增 ${rep.added} · 更新 ${rep.updated}）`,
          };
        } catch (e) {
          message = {
            kind: 'ok',
            text: `登录成功：${session?.userName || r.userId}；云端数据同步失败：${extractError(e)}`,
          };
        }
        notifySessionChanged();
      });
    } else {
      message = { kind: 'err', text: r.message ?? '登录失败' };
    }
  }

  async function doCaptchaLogin() {
    pending = true;
    message = null;
    try {
      applyLoginResult(await authApi.loginByCaptcha(phone.trim(), captcha.trim()));
    } catch (e) {
      message = { kind: 'err', text: extractError(e) };
    } finally {
      pending = false;
    }
  }

  async function doPasswordLogin() {
    pending = true;
    message = null;
    try {
      applyLoginResult(await authApi.loginByPassword(username.trim(), password));
    } catch (e) {
      message = { kind: 'err', text: extractError(e) };
    } finally {
      pending = false;
    }
  }

  /**
   * "刷新" = 校验登录态，而不是重新登录。
   * 服务端确认 token 无效时才提示需要重新扫码；网络异常或刷新接口失败
   * 都不会清掉本地会话，避免"登录成功→点刷新→显示登录失败"的误导。
   */
  async function doRefresh() {
    pending = true;
    try {
      const st = await authApi.getSessionStatus();
      if (!st.loggedIn) {
        session = null;
        message = { kind: 'err', text: st.message ?? '本地登录凭据已丢失，请重新扫码登录' };
        return;
      }
      session = {
        userId: st.userId ?? session?.userId ?? 0,
        userName: st.userName ?? session?.userName ?? '',
      };
      if (st.valid) {
        message = {
          kind: 'ok',
          text: `登录有效：${session.userName || session.userId}${st.vipType ? ` · VIP${st.vipType}` : ''}`,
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

  /** 手动同步酷狗云端收藏与歌单 */
  async function doSync() {
    syncing = true;
    try {
      const rep = await providerApi.syncKugou();
      const favs = await providerApi.remoteFavorites('kugou');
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
      await authApi.logout();
      session = null;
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
      <p class="risk-title">社区接口登录（非官方授权）</p>
      <p class="risk-desc">
        此登录方式对接第三方社区/逆向接口，非酷狗官方开放平台授权。
        登录会话仅保存在本地用户数据目录、不会写入数据库，也不会把 token 返回界面。
        使用风险与合规责任由你自行承担，可随时用下方开关关闭。
      </p>
    </div>
  </div>

  <div class="optin-row">
    <span>启用社区接口登录</span>
    <button class="switch" class:on={enabled} onclick={toggleEnabled} disabled={pending} role="switch" aria-checked={enabled} aria-label="启用或关闭社区接口登录">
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
        <p class="session-title">已登录：{session.userName || session.userId}</p>
        <p class="muted">用户 ID：{session.userId}</p>
      </div>
      <div class="btn-row">
        <button class="btn primary" onclick={doSync} disabled={pending || syncing}>
          <CloudDownload size={14} /> {syncing ? '正在同步…' : '同步收藏'}
        </button>
        <button class="btn" onclick={doRefresh} disabled={pending || syncing}><RefreshCw size={14} /> 刷新</button>
        <button class="btn" onclick={doLogout} disabled={pending || syncing}><LogOut size={14} /> 退出</button>
      </div>
    </div>
  {:else if enabled && !loading}
    <div class="tabs">
      <button class:active={mode === 'qr'} onclick={() => (mode = 'qr')}><QrCode size={14} /> 二维码登录</button>
      <button class:active={mode === 'captcha'} onclick={() => (mode = 'captcha')}><Smartphone size={14} /> 验证码登录</button>
      <button class:active={mode === 'password'} onclick={() => (mode = 'password')}><KeyRound size={14} /> 密码登录</button>
    </div>

    {#if mode === 'qr'}
      <div class="qr-panel">
        <p class="hint">推荐使用：手机酷狗 App 扫码后确认登录，无需短信验证码。</p>
        {#if qrInfo?.qrImg}
          <div class="qr-image">
            <img src={qrInfo.qrImg} alt="酷狗登录二维码" />
            {#if qrState === 'expired'}
              <div class="qr-overlay">二维码已过期</div>
            {/if}
          </div>
        {:else}
          <div class="qr-placeholder"><QrCode size={48} /></div>
        {/if}
        <p class="qr-status">
          {#if qrState === 'waiting'}⏳ 等待扫码…
          {:else if qrState === 'scanned'}✅ 已扫码，请在手机上确认
          {:else if qrState === 'confirmed'}🎉 登录成功
          {:else if qrState === 'expired'}⚠️ 已过期
          {:else}点击下方按钮生成二维码{/if}
        </p>
        <div class="btn-row">
          <button class="btn primary" onclick={startQrLogin} disabled={pending}>
            <RefreshCw size={14} /> {qrInfo ? '刷新二维码' : '生成二维码'}
          </button>
          {#if qrInfo}
            <button class="btn" onclick={() => { stopQrPolling(); qrInfo = null; qrState = null; }}>清除</button>
          {/if}
        </div>
      </div>
    {:else if mode === 'captcha'}
      <div class="form">
        <label>手机号<input type="tel" bind:value={phone} placeholder="11 位手机号" maxlength="11" /></label>
        <div class="row">
          <input type="text" bind:value={captcha} placeholder="验证码" maxlength="8" />
          <button class="btn" onclick={doSendCaptcha} disabled={pending || phone.trim().length !== 11}>
            <Send size={14} /> {captchaSent ? '重发' : '发送验证码'}
          </button>
        </div>
        <button class="btn primary" onclick={doCaptchaLogin} disabled={pending || !phone || !captcha}>登录</button>
      </div>
    {:else}
      <div class="form">
        <label>账号<input type="text" bind:value={username} placeholder="酷狗账号" /></label>
        <label>密码<input type="password" bind:value={password} placeholder="密码" /></label>
        <button class="btn primary" onclick={doPasswordLogin} disabled={pending || !username || !password}>登录</button>
        <p class="hint">密码登录可能触发风控（错误码 20028），此时请改用验证码登录。</p>
      </div>
    {/if}
  {:else if !loading}
    <p class="muted disabled-hint">社区接口登录当前已关闭。开启开关后可进行验证码/密码登录。</p>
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
  .tabs {
    display: flex;
    gap: 4px;
    border-bottom: 1px solid var(--divider);
  }
  .tabs button {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    padding: 9px 14px;
    font-size: 12.5px;
    font-weight: 500;
    border: none;
    border-bottom: 2px solid transparent;
    background: transparent;
    color: var(--text-muted);
    cursor: pointer;
    transition: color var(--t-fast) var(--ease), border-color var(--t-fast) var(--ease);
  }
  .tabs button:hover {
    color: var(--text);
  }
  .tabs button.active {
    color: var(--accent);
    border-bottom-color: var(--accent);
    font-weight: 600;
  }
  .form {
    display: flex;
    flex-direction: column;
    gap: 12px;
    padding-top: 6px;
    max-width: 420px;
  }
  .form label {
    display: flex;
    flex-direction: column;
    gap: 6px;
    font-size: 12px;
    font-weight: 500;
    color: var(--text-muted);
  }
  .form input,
  .row input {
    height: 36px;
    padding: 0 12px;
    font-size: 13px;
    border: 1px solid var(--border);
    border-radius: var(--r-md);
    background: var(--input-bg);
    color: var(--text);
    outline: none;
    transition: border-color var(--t-fast) var(--ease), box-shadow var(--t-fast) var(--ease);
  }
  .form input:hover,
  .row input:hover {
    border-color: var(--text-faint);
  }
  .form input:focus,
  .row input:focus {
    border-color: var(--accent);
    box-shadow: var(--focus-ring);
  }
  .row {
    display: flex;
    gap: 8px;
  }
  .row input {
    flex: 1;
  }
  .hint {
    margin: 0;
    font-size: 11.5px;
    color: var(--text-muted);
    line-height: 1.5;
  }
  .qr-panel {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 12px;
    padding: 10px 0 4px;
  }
  .qr-image {
    position: relative;
    width: 184px;
    height: 184px;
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
    background: rgba(255, 255, 255, 0.9);
    color: #b91c1c;
    font-size: 12.5px;
    font-weight: 600;
    border-radius: var(--r-md);
  }
  .qr-placeholder {
    width: 184px;
    height: 184px;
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
