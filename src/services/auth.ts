import { invoke } from '@tauri-apps/api/core';

export interface LoginResult {
  success: boolean;
  userId: number | null;
  userName: string | null;
  vipType: number | null;
  message: string | null;
  /** token 永不返回前端 */
}

export interface CaptchaResult {
  success: boolean;
  errorCode: number | null;
  message: string | null;
}

export interface LoginSession {
  userId: number;
  userName: string;
}

/** 会话校验结果：valid=false 且 loggedIn=true 表示"本地有凭据但服务端不认" */
export interface SessionStatus {
  loggedIn: boolean;
  valid: boolean;
  userId: number | null;
  userName: string | null;
  vipType: number | null;
  message: string | null;
}

export interface QrCodeInfo {
  qrCode: string;
  qrUrl: string | null;
  qrImg: string | null;
  expireSecs: number | null;
}

export type QrCodeState = 'waiting' | 'scanned' | 'confirmed' | 'expired' | 'error';

export interface QrCheckResult {
  state: QrCodeState;
  loginResult: LoginResult | null;
  message: string | null;
}

export const authApi = {
  async isCommunityLoginEnabled(): Promise<boolean> {
    return invoke('get_community_login_enabled');
  },
  async setCommunityLoginEnabled(enabled: boolean): Promise<void> {
    return invoke('set_community_login_enabled', { enabled });
  },
  async getSession(): Promise<LoginSession | null> {
    return invoke('get_login_session');
  },
  async sendCaptcha(phone: string): Promise<CaptchaResult> {
    return invoke('send_captcha', { phone });
  },
  async loginByCaptcha(phone: string, captcha: string): Promise<LoginResult> {
    return invoke('login_by_captcha', { phone, captcha });
  },
  async loginByPassword(username: string, password: string): Promise<LoginResult> {
    return invoke('login_by_password', { username, password });
  },
  async refresh(): Promise<LoginResult> {
    return invoke('refresh_login');
  },
  /** 校验登录态（服务端确认 token），失败不会清空本地会话 */
  async getSessionStatus(): Promise<SessionStatus> {
    return invoke('get_login_session_status');
  },
  async logout(): Promise<void> {
    return invoke('community_logout');
  },
  async qrGetCode(): Promise<QrCodeInfo> {
    return invoke('qr_get_code');
  },
  async qrCheckState(info: QrCodeInfo): Promise<QrCheckResult> {
    return invoke('qr_check_state', { info });
  },
};

/** 网易云音乐原生直连认证 API（仅二维码扫码登录） */
export const neteaseAuthApi = {
  async isCommunityLoginEnabled(): Promise<boolean> {
    return invoke('netease_get_community_login_enabled');
  },
  async setCommunityLoginEnabled(enabled: boolean): Promise<void> {
    return invoke('netease_set_community_login_enabled', { enabled });
  },
  async getSession(): Promise<LoginSession | null> {
    return invoke('netease_get_login_session');
  },
  async getSessionStatus(): Promise<SessionStatus> {
    return invoke('netease_get_login_session_status');
  },
  async logout(): Promise<void> {
    return invoke('netease_logout');
  },
  async qrGetCode(): Promise<QrCodeInfo> {
    return invoke('netease_qr_get_code');
  },
  async qrCheckState(info: QrCodeInfo): Promise<QrCheckResult> {
    return invoke('netease_qr_check_state', { info });
  },
};
