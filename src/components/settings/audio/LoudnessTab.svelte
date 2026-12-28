<script lang="ts">
  import { onMount } from 'svelte';
  import { listen } from '@tauri-apps/api/event';
  import { Activity, Disc3, FolderSearch, Loader2, ShieldAlert, XCircle, RotateCcw } from '@lucide/svelte';
  import {
    audioCenterApi,
    type AlbumLoudnessReport,
    type CachedLoudnessRow,
    type LoudnessScanProgress,
    type ReplayGainSettings,
    type RgMode,
    type SongLoudnessDetail,
  } from '../../../services/audioCenter';
  import { playerStore } from '../../../stores/player.svelte';

  interface Props {
    onsaved?: () => void;
  }
  let { onsaved }: Props = $props();

  let rg = $state<ReplayGainSettings | null>(null);
  let curDetail = $state<SongLoudnessDetail | null>(null);
  let albumReport = $state<AlbumLoudnessReport | null>(null);
  let recentRows = $state<CachedLoudnessRow[]>([]);
  let scanning = $state(false);
  let scanProg = $state<LoudnessScanProgress | null>(null);
  let analyzingSong = $state(false);
  let analyzingAlbum = $state(false);
  let forceRescan = $state(false);
  let clippedSamples = $state(0);
  let err = $state<string | null>(null);
  let notice = $state<string | null>(null);
  let saveTimer: ReturnType<typeof setTimeout> | null = null;

  const TARGET_PRESETS = [
    { lufs: -23, label: '-23 LUFS (EBU R128 广播)' },
    { lufs: -18, label: '-18 LUFS (ReplayGain 2.0)' },
    { lufs: -16, label: '-16 LUFS (Apple/播客)' },
    { lufs: -14, label: '-14 LUFS (流媒体响度)' },
  ];

  async function loadAll() {
    err = null;
    try {
      const [cfg, rows, pipe] = await Promise.all([
        audioCenterApi.getReplaygainSettings(),
        audioCenterApi.listAnalyzedLoudness(60),
        audioCenterApi.getAudioPipelineStatus().catch(() => null),
      ]);
      rg = cfg;
      recentRows = rows;
      if (pipe) clippedSamples = pipe.telemetry.clippedSamples;
      await refreshCurrentSongInfo();
    } catch (e) {
      err = String(e);
    }
  }

  async function refreshCurrentSongInfo() {
    const sid = playerStore.state.currentSongId;
    if (sid !== null && sid !== undefined) {
      curDetail = await audioCenterApi.getSongLoudnessInfo(sid).catch(() => null);
    } else {
      curDetail = null;
    }
  }

  function updateRg(patch: Partial<ReplayGainSettings>, immediate = false) {
    if (!rg) return;
    const next = { ...rg, ...patch };
    rg = next;
    if (saveTimer) clearTimeout(saveTimer);
    saveTimer = setTimeout(async () => {
      try {
        rg = await audioCenterApi.setReplaygainSettings(next);
        onsaved?.();
      } catch (e) {
        err = String(e);
      }
    }, immediate ? 0 : 120);
  }

  async function analyzeCurrentSong() {
    const sid = playerStore.state.currentSongId;
    if (sid === null || sid === undefined) return;
    analyzingSong = true;
    err = null;
    try {
      await audioCenterApi.analyzeSongLoudness(sid);
      await refreshCurrentSongInfo();
      recentRows = await audioCenterApi.listAnalyzedLoudness(60);
      notice = '已完成 ITU-R BS.1770-4 / EBU R128 单曲感知响度与 4× 过采样真峰值分析';
    } catch (e) {
      err = String(e);
    } finally {
      analyzingSong = false;
    }
  }

  async function analyzeCurrentAlbum() {
    if (!curDetail?.album) return;
    analyzingAlbum = true;
    err = null;
    try {
      albumReport = await audioCenterApi.analyzeAlbumLoudness(curDetail.album, curDetail.artist);
      await refreshCurrentSongInfo();
      recentRows = await audioCenterApi.listAnalyzedLoudness(60);
      notice = `专辑「${albumReport.album}」分析完成（${albumReport.trackCount} 首）`;
    } catch (e) {
      err = String(e);
    } finally {
      analyzingAlbum = false;
    }
  }

  async function startLibraryScan() {
    err = null;
    notice = null;
    try {
      const res = await audioCenterApi.scanLibraryLoudness(forceRescan);
      if (res.total === 0) {
        notice = '本地音乐库暂无可扫描曲目';
        return;
      }
      scanning = true;
      scanProg = {
        done: 0,
        total: res.total,
        analyzed: 0,
        skipped: 0,
        failed: 0,
        currentTitle: '准备扫描…',
        finished: false,
      };
    } catch (e) {
      err = String(e);
    }
  }

  async function cancelScan() {
    await audioCenterApi.cancelLoudnessScan().catch(() => {});
  }

  async function resetClips() {
    await audioCenterApi.resetAudioClipCounter().catch(() => {});
    clippedSamples = 0;
  }

  $effect(() => {
    void playerStore.state.currentSongId;
    void refreshCurrentSongInfo();
  });

  onMount(() => {
    let disposed = false;
    void loadAll();
    let un: (() => void) | null = null;
    listen<LoudnessScanProgress>('loudness-scan-progress', (e) => {
      if (disposed) return;
      scanProg = e.payload;
      if (e.payload.finished) {
        scanning = false;
        notice = `扫描完成：新分析 ${e.payload.analyzed} 首，命中缓存跳过 ${e.payload.skipped} 首，失败 ${e.payload.failed} 首`;
        void audioCenterApi.listAnalyzedLoudness(60).then((r) => (recentRows = r));
        void refreshCurrentSongInfo();
      }
    })
      .then((u) => {
        if (disposed) u();
        else un = u;
      })
      .catch(() => {});

    return () => {
      disposed = true;
      un?.();
      if (saveTimer) clearTimeout(saveTimer);
    };
  });
</script>

{#if rg}
  <div class="rg-wrap">
    {#if notice}<div class="tip ok">{notice}</div>{/if}
    {#if err}<div class="tip err">{err}</div>{/if}

    <div class="subcard">
      <div class="row">
        <div>
          <h4>ReplayGain 2.0 / EBU R128 响度标准化</h4>
          <p class="hint">
            优先读取文件内嵌 <code>REPLAYGAIN_*</code> / <code>R128_*</code> 标签，无标签时自动回退至本地 ITU-R BS.1770-4 扫描缓存。
            <strong>分析结果仅保存在本地 SQLite，绝不改写原始音频文件。</strong>
          </p>
        </div>
        <div class="seg">
          {#each [['off', '关闭'], ['track', '单曲 (Track)'], ['album', '专辑 (Album)']] as [m, lbl] (m)}
            <button
              class="seg-btn"
              class:active={rg.mode === m}
              onclick={() => updateRg({ mode: m as RgMode }, true)}
            >{lbl}</button>
          {/each}
        </div>
      </div>

      <div class="target-row">
        <span class="lbl">目标感知响度（当前 <strong class="t-num">{rg.targetLufs.toFixed(1)} LUFS</strong>）</span>
        <div class="chips">
          {#each TARGET_PRESETS as tp (tp.lufs)}
            <button
              class="chip"
              class:active={Math.abs(rg.targetLufs - tp.lufs) < 0.25}
              onclick={() => updateRg({ targetLufs: tp.lufs }, true)}
            >{tp.label}</button>
          {/each}
        </div>
      </div>

      <div class="sliders">
        <label class="ctrl">
          <span>目标响度微调 ({rg.targetLufs.toFixed(1)} LUFS)</span>
          <input type="range" min="-30" max="-10" step="0.5" value={rg.targetLufs}
            oninput={(e) => updateRg({ targetLufs: Number((e.currentTarget as HTMLInputElement).value) })} />
        </label>
        <label class="ctrl">
          <span>已分析曲目前置增益 ({rg.preampDb >= 0 ? '+' : ''}{rg.preampDb.toFixed(1)} dB)</span>
          <input type="range" min="-12" max="12" step="0.5" value={rg.preampDb}
            oninput={(e) => updateRg({ preampDb: Number((e.currentTarget as HTMLInputElement).value) })} />
        </label>
        <label class="ctrl">
          <span>未分析曲目回退前置 ({rg.fallbackPreampDb >= 0 ? '+' : ''}{rg.fallbackPreampDb.toFixed(1)} dB)</span>
          <input type="range" min="-12" max="12" step="0.5" value={rg.fallbackPreampDb}
            oninput={(e) => updateRg({ fallbackPreampDb: Number((e.currentTarget as HTMLInputElement).value) })} />
        </label>
        <label class="ctrl">
          <span>最大正向提升上限 (+{rg.maxBoostDb.toFixed(1)} dB)</span>
          <input type="range" min="0" max="18" step="0.5" value={rg.maxBoostDb}
            oninput={(e) => updateRg({ maxBoostDb: Number((e.currentTarget as HTMLInputElement).value) })} />
        </label>
      </div>

      <div class="protect-row">
        <label class="chk">
          <input type="checkbox" checked={rg.preventClipping}
            onchange={(e) => updateRg({ preventClipping: (e.currentTarget as HTMLInputElement).checked }, true)} />
          <span>启用真峰值防削波保护（gain × TruePeak &gt; 0 dBFS 时自动回退增益）</span>
        </label>
        <div class="clip-box">
          <ShieldAlert size={13} />
          <span class="t-num">累计削波样本：{clippedSamples}</span>
          {#if clippedSamples > 0}
            <button class="link-btn" onclick={resetClips}><RotateCcw size={11} /> 清零</button>
          {/if}
        </div>
      </div>
    </div>

    <!-- 当前播放歌曲与专辑分析 -->
    <div class="subcard">
      <div class="row">
        <div>
          <h4>响度分析与扫描（ITU-R BS.1770-4 + 4× 过采样真峰值 dBTP）</h4>
          <p class="hint">
            {#if curDetail}
              当前曲目：<strong>{curDetail.title}</strong> · {curDetail.artist}
              {#if curDetail.album}（专辑：{curDetail.album}）{/if}
            {:else}
              播放任意本地曲目后可在此查看单曲/专辑详细响度与动态范围。
            {/if}
          </p>
        </div>
        <div class="grp">
          <button
            class="tool-btn"
            disabled={analyzingSong || playerStore.state.currentSongId == null}
            onclick={analyzeCurrentSong}
          >
            {#if analyzingSong}<Loader2 size={13} class="rm-spin" />{:else}<Activity size={13} />{/if}
            分析当前曲
          </button>
          <button
            class="tool-btn"
            disabled={analyzingAlbum || !curDetail?.album}
            onclick={analyzeCurrentAlbum}
          >
            {#if analyzingAlbum}<Loader2 size={13} class="rm-spin" />{:else}<Disc3 size={13} />{/if}
            分析当前专辑
          </button>
        </div>
      </div>

      {#if curDetail}
        <div class="metrics-grid">
          <div class="metric">
            <span class="m-lbl">内嵌音频标签</span>
            <strong class="t-num">
              {#if curDetail.embeddedTag?.trackGainDb != null}
                单曲 {curDetail.embeddedTag.trackGainDb >= 0 ? '+' : ''}{curDetail.embeddedTag.trackGainDb.toFixed(2)} dB
              {:else}
                无内嵌标签
              {/if}
            </strong>
          </div>
          <div class="metric">
            <span class="m-lbl">实测综合响度</span>
            <strong class="t-num">
              {curDetail.cachedScan ? `${curDetail.cachedScan.integratedLufs.toFixed(2)} LUFS` : '未扫描'}
            </strong>
          </div>
          <div class="metric">
            <span class="m-lbl">真峰值 (True Peak)</span>
            <strong class="t-num">
              {curDetail.cachedScan ? `${curDetail.cachedScan.truePeakDbtp.toFixed(2)} dBTP` : '—'}
            </strong>
          </div>
          <div class="metric">
            <span class="m-lbl">动态范围 (LRA)</span>
            <strong class="t-num">
              {curDetail.cachedScan ? `${curDetail.cachedScan.loudnessRangeLu.toFixed(1)} LU` : '—'}
            </strong>
          </div>
          <div class="metric">
            <span class="m-lbl">单曲 / 专辑增益 (@-18)</span>
            <strong class="t-num">
              {#if curDetail.cachedScan}
                {curDetail.cachedScan.trackGainDb >= 0 ? '+' : ''}{curDetail.cachedScan.trackGainDb.toFixed(2)} /
                {curDetail.cachedScan.albumGainDb != null
                  ? `${curDetail.cachedScan.albumGainDb >= 0 ? '+' : ''}${curDetail.cachedScan.albumGainDb.toFixed(2)} dB`
                  : '—'}
              {:else}
                —
              {/if}
            </strong>
          </div>
        </div>
      {/if}

      {#if albumReport}
        <div class="album-box">
          <strong>专辑聚合分析：{albumReport.album}（{albumReport.trackCount} 首）</strong>
          <span class="t-num">
            专辑综合响度：{albumReport.albumLufs?.toFixed(2) ?? '—'} LUFS ·
            专辑增益：{albumReport.albumGainDb != null ? `${albumReport.albumGainDb >= 0 ? '+' : ''}${albumReport.albumGainDb.toFixed(2)} dB` : '—'} ·
            专辑峰值：{albumReport.albumPeak?.toFixed(4) ?? '—'}
          </span>
        </div>
      {/if}

      <!-- 批量全库扫描 -->
      <div class="scan-bar">
        <label class="chk">
          <input type="checkbox" bind:checked={forceRescan} disabled={scanning} />
          <span>强制重新扫描已缓存曲目</span>
        </label>
        <div class="grp">
          {#if scanning}
            <button class="tool-btn danger" onclick={cancelScan}><XCircle size={13} /> 取消扫描</button>
          {:else}
            <button class="tool-btn active" onclick={startLibraryScan}>
              <FolderSearch size={13} /> 扫描本地音乐库响度
            </button>
          {/if}
        </div>
      </div>

      {#if scanProg && (scanning || scanProg.done > 0)}
        <div class="prog-box">
          <div class="prog-top">
            <span>{scanning ? `正在分析：${scanProg.currentTitle}` : '批量扫描已结束'}</span>
            <span class="t-num">{scanProg.done} / {scanProg.total}</span>
          </div>
          <div class="prog-track">
            <div class="prog-fill" style="width:{scanProg.total > 0 ? (scanProg.done / scanProg.total) * 100 : 0}%"></div>
          </div>
        </div>
      {/if}

      {#if recentRows.length > 0}
        <div class="table-wrap">
          <table>
            <thead>
              <tr>
                <th>文件路径 / 专辑</th>
                <th>综合响度</th>
                <th>LRA</th>
                <th>真峰值</th>
                <th>单曲增益</th>
                <th>专辑增益</th>
              </tr>
            </thead>
            <tbody class="t-num">
              {#each recentRows.slice(0, 15) as row (row.filePath)}
                <tr>
                  <td class="path-cell" title={row.filePath}>
                    {row.filePath.split(/[/\\]/).pop()}
                    {#if row.album}<small> · {row.album}</small>{/if}
                  </td>
                  <td>{row.integratedLufs.toFixed(1)} LUFS</td>
                  <td>{row.loudnessRangeLu.toFixed(1)} LU</td>
                  <td class:hot={row.truePeakDbtp > -0.2}>{row.truePeakDbtp.toFixed(2)} dBTP</td>
                  <td>{row.trackGainDb >= 0 ? '+' : ''}{row.trackGainDb.toFixed(2)} dB</td>
                  <td>{row.albumGainDb != null ? `${row.albumGainDb >= 0 ? '+' : ''}${row.albumGainDb.toFixed(2)} dB` : '—'}</td>
                </tr>
              {/each}
            </tbody>
          </table>
        </div>
      {/if}
    </div>
  </div>
{/if}

<style>
  .rg-wrap {
    display: flex;
    flex-direction: column;
    gap: 12px;
  }
  .subcard {
    background: var(--surface-2);
    border: 1px solid var(--border);
    border-radius: var(--r-md);
    padding: 12px;
    display: flex;
    flex-direction: column;
    gap: 10px;
  }
  .row {
    display: flex;
    justify-content: space-between;
    align-items: flex-start;
    gap: 10px;
    flex-wrap: wrap;
  }
  h4 {
    margin: 0;
    font-size: 13.5px;
  }
  .hint {
    margin: 3px 0 0;
    font-size: 11.5px;
    color: var(--text-3);
    line-height: 1.45;
  }
  .seg {
    display: inline-flex;
    background: var(--surface);
    border: 1px solid var(--border);
    border-radius: var(--r-sm);
    padding: 2px;
    gap: 2px;
  }
  .seg-btn,
  .chip,
  .tool-btn {
    display: inline-flex;
    align-items: center;
    gap: 5px;
    padding: 5px 10px;
    font-size: 12px;
    border-radius: var(--r-sm);
    border: 1px solid var(--border);
    background: var(--surface);
    color: var(--text-2);
    cursor: pointer;
  }
  .seg-btn {
    border: none;
    background: transparent;
  }
  .seg-btn.active,
  .chip.active,
  .tool-btn.active {
    background: var(--accent-soft);
    color: var(--accent);
    border-color: var(--accent);
    font-weight: 600;
  }
  .tool-btn.danger {
    color: #fb7185;
    border-color: rgba(244, 63, 94, 0.4);
  }
  .tool-btn:disabled {
    opacity: 0.45;
    cursor: default;
  }
  .target-row {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .lbl {
    font-size: 12px;
    color: var(--text-2);
  }
  .chips,
  .grp {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
    align-items: center;
  }
  .sliders {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(210px, 1fr));
    gap: 10px 14px;
  }
  .ctrl {
    display: flex;
    flex-direction: column;
    gap: 4px;
    font-size: 11.5px;
    color: var(--text-2);
  }
  .ctrl input[type='range'] {
    accent-color: var(--accent);
  }
  .protect-row,
  .scan-bar {
    display: flex;
    justify-content: space-between;
    align-items: center;
    flex-wrap: wrap;
    gap: 8px;
    padding-top: 6px;
    border-top: 1px dashed var(--border);
  }
  .chk {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    font-size: 12px;
    color: var(--text-2);
    cursor: pointer;
  }
  .clip-box {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    font-size: 12px;
    color: var(--text-2);
  }
  .link-btn {
    border: none;
    background: transparent;
    color: var(--accent);
    font-size: 11.5px;
    display: inline-flex;
    align-items: center;
    gap: 3px;
    cursor: pointer;
  }
  .metrics-grid {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(150px, 1fr));
    gap: 8px;
  }
  .metric {
    background: var(--surface);
    border: 1px solid var(--border);
    border-radius: var(--r-sm);
    padding: 8px 10px;
    display: flex;
    flex-direction: column;
    gap: 3px;
  }
  .m-lbl {
    font-size: 10.5px;
    color: var(--text-3);
  }
  .metric strong {
    font-size: 12.5px;
  }
  .album-box {
    display: flex;
    flex-direction: column;
    gap: 3px;
    font-size: 12px;
    padding: 8px 10px;
    border-radius: var(--r-sm);
    background: var(--accent-soft);
    color: var(--accent);
  }
  .prog-box {
    display: flex;
    flex-direction: column;
    gap: 5px;
  }
  .prog-top {
    display: flex;
    justify-content: space-between;
    font-size: 11.5px;
    color: var(--text-2);
  }
  .prog-track {
    height: 6px;
    border-radius: 99px;
    background: var(--surface);
    overflow: hidden;
  }
  .prog-fill {
    height: 100%;
    background: var(--accent);
    transition: width 0.2s;
  }
  .table-wrap {
    overflow-x: auto;
    border: 1px solid var(--border);
    border-radius: var(--r-sm);
  }
  table {
    width: 100%;
    border-collapse: collapse;
    font-size: 11.5px;
  }
  th,
  td {
    padding: 6px 8px;
    text-align: left;
    border-bottom: 1px solid var(--border);
    white-space: nowrap;
  }
  th {
    background: var(--surface);
    color: var(--text-3);
    font-weight: 600;
  }
  .path-cell {
    max-width: 240px;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .path-cell small {
    color: var(--text-3);
  }
  td.hot {
    color: #fb7185;
    font-weight: 600;
  }
  .tip {
    font-size: 12px;
    padding: 6px 10px;
    border-radius: var(--r-sm);
  }
  .tip.ok {
    background: rgba(16, 185, 129, 0.14);
    color: #34d399;
  }
  .tip.err {
    background: rgba(244, 63, 94, 0.14);
    color: #fb7185;
  }
</style>
