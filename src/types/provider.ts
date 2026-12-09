export type Capability =
  | 'accountLogin'
  | 'userProfile'
  | 'favoriteTracks'
  | 'favoriteAlbums'
  | 'playlists'
  | 'playlistTracks'
  | 'onlinePlayback';

export type CapabilityStatus = 'supported' | 'restricted' | 'unsupported' | 'unverified';

export interface CapabilityInfo {
  capability: Capability;
  status: CapabilityStatus;
  reason: string;
}

export const CAPABILITY_LABELS: Record<Capability, string> = {
  accountLogin: '账号授权登录',
  userProfile: '账号基本信息',
  favoriteTracks: '收藏歌曲',
  favoriteAlbums: '收藏专辑',
  playlists: '用户歌单',
  playlistTracks: '歌单歌曲',
  onlinePlayback: '在线播放',
};

export const STATUS_LABELS: Record<CapabilityStatus, string> = {
  supported: '已支持',
  restricted: '受限',
  unsupported: '不支持',
  unverified: '待确认',
};
