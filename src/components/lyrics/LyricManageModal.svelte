<script lang="ts">
  import {
    X,
    Upload,
    Search,
    Languages,
    Tag,
    Trash2,
    Check,
    Loader2,
    AlertTriangle,
    FileText,
    Sparkles,
  } from '@lucide/svelte';
  import { lyricsApi, type ManualTranslationEdit } from '../../services/lyrics';
  import {
    formatLyricFormatLabel,
    formatLyricSourceLabel,
    pickTranslationText,
  } from '../../services/lyricSync';
  import { noticeStore } from '../../stores/notice.svelte';
  import type {
    AudioTagSummary,
    LocalLyricCandidate,
    Lyrics,
  } from '../../types/music';

  interface Props {
    songId: number;
    songTitle: string;
    songArtist: string;
    lyrics: Lyrics | null;
    onclose: () => void;
    onupdated: (next: Lyrics) => void;
  }

  let { songId, songTitle, songArtist, lyrics, onclose, onupdated }: Props = $props();

  type TabId = 'import' | 'search' | 'translate' | 'tags';
  let tab = $state<TabId>('import');
  let busy = $state(false);
  let errorMsg = $state<string | null>(null);
  let mainInput: HTMLInputElement | null = $state(null);
  let trInput: HTMLInputElement | null = $state(null);
  let trLang = $state('zh');
  let dragRole = $state<'main' | 'translation' | null>(null);

  // 本地搜索
  let searchQuery = $state('');
  let searching = $state(false);
  let candidates = $state<LocalLyricCandidate[]>([]);
  let searchedOnce = $state(false);

  // 手动译文编辑
  let draftEdits = $state<Record<number, string>>({});
  let editDirty = $state(false);

  // 音频标签
  let audioTags = $state<AudioTagSummary | null>(null);
  let tagsLoading = $state(false);
  let tagsLoadedFor = $state<number | null>(null);

  $effect(() => {
    // 切换歌曲或打开译文标签页时初始化编辑草稿
    const map: Record<number, string> = {};
    if (lyrics) {
      lyrics.lines.forEach((line, idx) => {
        map[idx] = pickTranslationText(line, trLang) ?? '';
      });
    }
    draftEdits = map;
    editDirty = false;
  });

  $effect(() => {
    if (tab === 'search' && !searchedOnce) {
      searchQuery = songTitle.trim();
      void runSearch();
    }
  });

  $effect(() => {
    if (tab === 'tags' && tagsLoadedFor !== songId) {
      tagsLoadedFor = songId;
      tagsLoading = true;
      lyricsApi
        .readSongAudioTags(songId)
        .then((res) => {
          audioTags = res;
        })
        .catch((e) => {
          errorMsg = String(e);
          audioTags = null;
        })
        .finally(() => {
          tagsLoading = false;
        });
    }
  });

  async function importFile(file: File, role: 'main' | 'translation') {
    busy = true;
    errorMsg = null;
    try {
      const content = await file.text();
      const updated =
        role === 'main'
          ? await lyricsApi.importSongLyrics({
              songId,
              fileName: file.name,
              content,
            })
          : await lyricsApi.importSongTranslation({
              songId,
              lang: trLang,
              fileName: file.name,
              content,
            });
      onupdated(updated);
      const warn = updated.warnings?.length ? `（${updated.warnings[0]}）` : '';
      noticeStore.show(
        role === 'main'
          ? `已导入主歌词「${file.name}」· ${formatLyricFormatLabel(updated.format)}${warn}`
          : `已关联翻译歌词「${file.name}」${warn}`,
        4500,
      );
    } catch (e) {
      errorMsg = String(e);
    } finally {
      busy = false;
    }
  }

  function onFilePicked(e: Event, role: 'main' | 'translation') {
    const input = e.currentTarget as HTMLInputElement;
    const file = input.files?.[0];
    input.value = '';
    if (file) void importFile(file, role);
  }

  function onDropFile(e: DragEvent, role: 'main' | 'translation') {
    e.preventDefault();
    dragRole = null;
    const file = e.dataTransfer?.files?.[0];
    if (file) void importFile(file, role);
  }

  async function runSearch() {
    searching = true;
    errorMsg = null;
    searchedOnce = true;
    try {
      candidates = await lyricsApi.searchLocalLyrics(searchQuery.trim(), 50);
    } catch (e) {
      errorMsg = String(e);
      candidates = [];
    } finally {
      searching = false;
    }
  }

  async function bindLocalPath(path: string, role: 'main' | 'translation') {
    busy = true;
    errorMsg = null;
    try {
      const updated =
        role === 'main'
          ? await lyricsApi.importSongLyrics({ songId, filePath: path })
          : await lyricsApi.importSongTranslation({ songId, lang: trLang, filePath: path });
      onupdated(updated);
      noticeStore.show(
        role === 'main' ? '已绑定本地歌词文件' : '已关联本地翻译文件',
        3500,
      );
    } catch (e) {
      errorMsg = String(e);
    } finally {
      busy = false;
    }
  }

  async function fetchFromPlatform(saveNextToAudio = false) {
    busy = true;
    errorMsg = null;
    try {
      const updated = await lyricsApi.fetchPlatformLyrics(songId, saveNextToAudio);
      onupdated(updated);
      if (updated.lines.length > 0) {
        const flags = [
          formatLyricFormatLabel(updated.format),
          updated.hasWordTiming ? '逐字' : '',
          updated.hasTranslation ? '双语' : '',
        ]
          .filter(Boolean)
          .join(' · ');
        noticeStore.show(`已从平台拉取并缓存到本地（${flags}）`, 4200);
      } else {
        noticeStore.show('平台暂未匹配到该曲目的逐字/双语歌词', 3800);
      }
    } catch (e) {
      errorMsg = String(e);
    } finally {
      busy = false;
    }
  }

  async function clearBinding(opts: {
    clearLyric?: boolean;
    clearTranslation?: boolean;
    clearManual?: boolean;
  }) {
    busy = true;
    errorMsg = null;
    try {
      const updated = await lyricsApi.clearSongLyricBinding(songId, opts);
      onupdated(updated);
      noticeStore.show('已恢复默认歌词关联', 3200);
    } catch (e) {
      errorMsg = String(e);
    } finally {
      busy = false;
    }
  }

  async function saveEdits() {
    if (!lyrics) return;
    busy = true;
    errorMsg = null;
    try {
      const edits: ManualTranslationEdit[] = [];
      lyrics.lines.forEach((line, idx) => {
        const before = pickTranslationText(line, trLang) ?? '';
        const after = (draftEdits[idx] ?? '').trim();
        if (after !== before.trim()) {
          edits.push({ lineIndex: idx, timeMs: line.timeMs, text: after });
        }
      });
      if (edits.length === 0) {
        noticeStore.show('译文没有变更', 2500);
        return;
      }
      const updated = await lyricsApi.saveSongTranslations(songId, edits, trLang);
      onupdated(updated);
      editDirty = false;
      noticeStore.show(`已保存 ${edits.length} 行手动译文（不会被在线歌词覆盖）`, 3800);
    } catch (e) {
      errorMsg = String(e);
    } finally {
      busy = false;
    }
  }

  function formatMsTag(ms: number): string {
    const mins = Math.floor(ms / 60000);
    const secs = Math.floor((ms % 60000) / 1000);
    const cs = Math.floor((ms % 1000) / 10);
    return `${String(mins).padStart(2, '0')}:${String(secs).padStart(2, '0')}.${String(cs).padStart(2, '0')}`;
  }
</script>

<svelte:window
  onkeydown={(e) => {
    if (e.key === 'Escape') {
      e.stopPropagation();
      onclose();
    }
  }}
/>

<div class="modal-backdrop" role="presentation" onclick={onclose}>
  <div
    class="modal-card"
    role="dialog"
    tabindex="-1"
    aria-modal="true"
    aria-label="歌词与标签管理"
    onclick={(e) => e.stopPropagation()}
    onkeydown={(e) => e.stopPropagation()}
  >
    <header class="modal-head">
      <div class="head-meta">
        <h3>歌词与标签管理</h3>
        <p class="truncate">{songTitle}{songArtist ? ` · ${songArtist}` : ''}</p>
      </div>
      <button type="button" class="icon-close" onclick={onclose} aria-label="关闭">
        <X size={16} />
      </button>
    </header>

    <div class="tabs" role="tablist">
      <button type="button" role="tab" aria-selected={tab === 'import'} class:active={tab === 'import'} onclick={() => (tab = 'import')}>
        <Upload size={13} /> 导入与信息
      </button>
      <button type="button" role="tab" aria-selected={tab === 'search'} class:active={tab === 'search'} onclick={() => (tab = 'search')}>
        <Search size={13} /> 搜索本地歌词
      </button>
      <button type="button" role="tab" aria-selected={tab === 'translate'} class:active={tab === 'translate'} onclick={() => (tab = 'translate')}>
        <Languages size={13} /> 译文编辑
      </button>
      <button type="button" role="tab" aria-selected={tab === 'tags'} class:active={tab === 'tags'} onclick={() => (tab = 'tags')}>
        <Tag size={13} /> 音频标签
      </button>
    </div>

    {#if errorMsg}
      <div class="err-bar" role="alert">
        <AlertTriangle size={14} />
        <span>{errorMsg}</span>
      </div>
    {/if}

    <div class="modal-body">
      {#if tab === 'import'}
        <!-- 当前状态概览 -->
        <section class="info-box">
          <div class="info-row">
            <span class="k">当前格式</span>
            <span class="v">
              {#if lyrics && lyrics.lines.length > 0}
                <span class="pill">{formatLyricFormatLabel(lyrics.format)}</span>
                <span class="pill subtle">{formatLyricSourceLabel(lyrics.source)}</span>
                {#if lyrics.hasWordTiming}<span class="pill accent"><Sparkles size={10} /> 逐字</span>{/if}
                {#if lyrics.hasTranslation}<span class="pill accent">双语</span>{/if}
                <span class="muted">{lyrics.lines.length} 行</span>
              {:else}
                <span class="muted">暂无歌词</span>
              {/if}
            </span>
          </div>
          {#if lyrics?.sourcePath}
            <div class="info-row">
              <span class="k">主歌词路径</span>
              <span class="v mono truncate" title={lyrics.sourcePath}>{lyrics.sourcePath}</span>
            </div>
          {/if}
          {#if lyrics?.translationSource}
            <div class="info-row">
              <span class="k">翻译来源</span>
              <span class="v">{lyrics.translationSource}{lyrics.translationPath ? ` · ${lyrics.translationPath}` : ''}</span>
            </div>
          {/if}
          {#if lyrics?.warnings && lyrics.warnings.length > 0}
            <div class="warn-list">
              {#each lyrics.warnings as w, wi (wi)}
                <div class="warn-item"><AlertTriangle size={12} /> {w}</div>
              {/each}
            </div>
          {/if}
        </section>

        <!-- 导入区：主歌词 + 翻译歌词 -->
        <div class="drop-grid">
          <div
            class="drop-card"
            class:over={dragRole === 'main'}
            role="button"
            tabindex="0"
            onclick={() => mainInput?.click()}
            onkeydown={(e) => e.key === 'Enter' && mainInput?.click()}
            ondragover={(e) => { e.preventDefault(); dragRole = 'main'; }}
            ondragleave={() => (dragRole = null)}
            ondrop={(e) => onDropFile(e, 'main')}
          >
            <FileText size={20} />
            <strong>导入主歌词文件</strong>
            <span>支持 .lrc / .elrc / .ttml / .xml / .yrc / .krc / .txt，点击或拖入</span>
            <input
              bind:this={mainInput}
              type="file"
              accept=".lrc,.elrc,.ttml,.xml,.yrc,.krc,.txt"
              hidden
              onchange={(e) => onFilePicked(e, 'main')}
            />
          </div>

          <div
            class="drop-card"
            class:over={dragRole === 'translation'}
            role="button"
            tabindex="0"
            onclick={() => trInput?.click()}
            onkeydown={(e) => e.key === 'Enter' && trInput?.click()}
            ondragover={(e) => { e.preventDefault(); dragRole = 'translation'; }}
            ondragleave={() => (dragRole = null)}
            ondrop={(e) => onDropFile(e, 'translation')}
          >
            <Languages size={20} />
            <strong>关联翻译歌词文件</strong>
            <span>按时间轴自动对齐至原文，语言代码：{trLang}</span>
            <input
              bind:this={trInput}
              type="file"
              accept=".lrc,.elrc,.ttml,.xml,.yrc,.txt"
              hidden
              onchange={(e) => onFilePicked(e, 'translation')}
            />
          </div>
        </div>

        <div class="actions-bar">
          <label class="lang-pick">
            翻译语言：
            <select bind:value={trLang}>
              <option value="zh">中文（zh）</option>
              <option value="en">英文（en）</option>
              <option value="ja">日文（ja）</option>
              <option value="romaji">罗马音（romaji）</option>
            </select>
          </label>
          <div class="btn-group">
            <button
              type="button"
              class="btn-pri"
              disabled={busy}
              onclick={() => void fetchFromPlatform(true)}
              title="优先向酷狗 KRC 与网易云 v1 拉取逐字与双语歌词，若存在则自动保存到本地"
            >
              {#if busy}<Loader2 size={12} class="rm-spin" />{:else}<Sparkles size={12} />{/if}
              从平台获取逐字/双语并存本地
            </button>
            <button
              type="button"
              class="btn-sm"
              disabled={busy}
              onclick={() => void clearBinding({ clearLyric: true, clearTranslation: false })}
            >
              <Trash2 size={12} /> 解绑主歌词
            </button>
            <button
              type="button"
              class="btn-sm"
              disabled={busy}
              onclick={() => void clearBinding({ clearLyric: false, clearTranslation: true })}
            >
              <Trash2 size={12} /> 解绑翻译
            </button>
          </div>
        </div>

        <!-- 元数据与未知扩展标签只读透视 -->
        {#if lyrics?.metadata}
          {@const md = lyrics.metadata}
          <section class="meta-box">
            <h4>歌词文件标签（导入保留未知扩展字段）</h4>
            <div class="meta-grid">
              {#if md.title}<div><span>标题</span><b>{md.title}</b></div>{/if}
              {#if md.artist}<div><span>歌手</span><b>{md.artist}</b></div>{/if}
              {#if md.album}<div><span>专辑</span><b>{md.album}</b></div>{/if}
              {#if md.lyricist}<div><span>作词</span><b>{md.lyricist}</b></div>{/if}
              {#if md.by}<div><span>制作</span><b>{md.by}</b></div>{/if}
              {#if md.language}<div><span>语言</span><b>{md.language}</b></div>{/if}
              {#if md.offsetMs !== 0}<div><span>内嵌偏移</span><b>{md.offsetMs} ms</b></div>{/if}
              {#each md.unknownTags.slice(0, 12) as [k, v], i (i)}
                <div><span class="mono">[{k}]</span><b class="truncate" title={v}>{v || '—'}</b></div>
              {/each}
            </div>
          </section>
        {/if}
      {:else if tab === 'search'}
        <div class="search-bar">
          <input
            type="text"
            placeholder="输入歌名或文件名筛选本地目录中的 .lrc / .ttml / .yrc…"
            bind:value={searchQuery}
            onkeydown={(e) => e.key === 'Enter' && void runSearch()}
          />
          <button type="button" class="btn-pri" disabled={searching} onclick={() => void runSearch()}>
            {#if searching}<Loader2 size={13} class="rm-spin" />{:else}<Search size={13} />{/if}
            搜索
          </button>
        </div>

        {#if searching}
          <div class="empty-tip"><Loader2 size={16} class="rm-spin" /> 正在扫描本地音乐目录…</div>
        {:else if candidates.length === 0}
          <div class="empty-tip">未在已配置的本地音乐目录中找到匹配的歌词文件，可切换到「导入与信息」直接上传。</div>
        {:else}
          <div class="cand-list">
            {#each candidates as c (c.path)}
              <div class="cand-row">
                <div class="cand-info">
                  <div class="cand-title">
                    <span class="truncate">{c.fileName}</span>
                    <span class="pill">{c.format}</span>
                    {#if c.hasWordTiming}<span class="pill accent">逐字</span>{/if}
                    {#if c.hasTranslation}<span class="pill accent">双语</span>{/if}
                  </div>
                  <div class="cand-sub truncate" title={c.path}>
                    {c.lineCount} 行 · {c.path}
                  </div>
                </div>
                <div class="cand-ops">
                  <button type="button" class="btn-sm" disabled={busy} onclick={() => void bindLocalPath(c.path, 'main')}>
                    设为主歌词
                  </button>
                  <button type="button" class="btn-sm" disabled={busy} onclick={() => void bindLocalPath(c.path, 'translation')}>
                    设为翻译
                  </button>
                </div>
              </div>
            {/each}
          </div>
        {/if}
      {:else if tab === 'translate'}
        {#if !lyrics || lyrics.lines.length === 0}
          <div class="empty-tip">当前歌曲暂无歌词，请先导入主歌词后再编辑翻译。</div>
        {:else}
          <div class="tr-head">
            <span class="muted">共 {lyrics.lines.length} 行 · 留空某行将清除该行手动译文</span>
            <div class="btn-group">
              <button
                type="button"
                class="btn-sm"
                disabled={busy}
                onclick={() => void clearBinding({ clearLyric: false, clearTranslation: false, clearManual: true })}
              >
                清除手改译文
              </button>
              <button type="button" class="btn-pri" disabled={busy || !editDirty} onclick={() => void saveEdits()}>
                {#if busy}<Loader2 size={13} class="rm-spin" />{:else}<Check size={13} />{/if}
                保存译文
              </button>
            </div>
          </div>
          <div class="tr-list">
            {#each lyrics.lines as line, i (i)}
              <div class="tr-row">
                <span class="tr-ts t-num">{formatMsTag(line.timeMs)}</span>
                <div class="tr-fields">
                  <div class="tr-orig">{line.text || '♪'}</div>
                  <input
                    type="text"
                    class="tr-input"
                    placeholder="输入该行译文…"
                    value={draftEdits[i] ?? ''}
                    oninput={(e) => {
                      draftEdits = { ...draftEdits, [i]: (e.currentTarget as HTMLInputElement).value };
                      editDirty = true;
                    }}
                  />
                </div>
              </div>
            {/each}
          </div>
        {/if}
      {:else}
        {#if tagsLoading}
          <div class="empty-tip"><Loader2 size={16} class="rm-spin" /> 正在只读解析音频标签…</div>
        {:else if !audioTags}
          <div class="empty-tip">当前歌曲为云端曲目或缺少本地音频文件，暂无本地 ID3 / Vorbis / MP4 标签。</div>
        {:else}
          <section class="info-box">
            <p class="readonly-note">以下元数据由 Lofty 只读解析（绝不修改原始音频文件）：</p>
            <div class="meta-grid">
              <div><span>文件</span><b class="mono truncate" title={audioTags.path}>{audioTags.path}</b></div>
              <div><span>标题</span><b>{audioTags.title || '—'}</b></div>
              <div><span>艺术家</span><b>{audioTags.artist || '—'}</b></div>
              <div><span>专辑</span><b>{audioTags.album || '—'}</b></div>
              <div><span>作词</span><b>{audioTags.lyricist || '—'}</b></div>
              <div><span>语言</span><b>{audioTags.language || '—'}</b></div>
              <div><span>年份</span><b>{audioTags.year ?? '—'}</b></div>
              <div><span>音轨</span><b>{audioTags.trackNumber ?? '—'}</b></div>
              <div>
                <span>内嵌歌词</span>
                <b>
                  {audioTags.hasEmbeddedLyrics
                    ? `有（${formatLyricFormatLabel(audioTags.embeddedLyricsFormat)}）`
                    : '无'}
                </b>
              </div>
            </div>
            {#if audioTags.embeddedLyricsPreview}
              <pre class="embed-pre">{audioTags.embeddedLyricsPreview}</pre>
            {/if}
          </section>
        {/if}
      {/if}
    </div>
  </div>
</div>

<style>
  .modal-backdrop {
    position: fixed;
    inset: 0;
    z-index: 120;
    display: grid;
    place-items: center;
    padding: 24px;
    background: rgba(8, 10, 16, 0.68);
    backdrop-filter: blur(8px);
  }
  .modal-card {
    width: min(740px, 100%);
    max-height: min(620px, 88vh);
    display: flex;
    flex-direction: column;
    border-radius: var(--r-lg, 16px);
    background: var(--panel-elevated, #171a24);
    border: 1px solid var(--border, rgba(255, 255, 255, 0.14));
    box-shadow: var(--shadow-lg, 0 24px 64px rgba(0, 0, 0, 0.5));
    color: var(--text, #f8fafc);
    overflow: hidden;
  }
  .modal-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    padding: 16px 20px 12px;
    border-bottom: 1px solid var(--border-soft, rgba(255, 255, 255, 0.08));
  }
  .head-meta {
    min-width: 0;
  }
  .head-meta h3 {
    margin: 0;
    font-size: 15px;
    font-weight: 650;
  }
  .head-meta p {
    margin: 2px 0 0;
    font-size: 12px;
    color: var(--text-muted, rgba(255, 255, 255, 0.6));
  }
  .icon-close {
    width: 30px;
    height: 30px;
    display: grid;
    place-items: center;
    border: none;
    border-radius: var(--r-sm, 8px);
    background: transparent;
    color: var(--text-muted);
    cursor: pointer;
  }
  .icon-close:hover {
    background: var(--panel-hover);
    color: var(--text);
  }
  .tabs {
    display: flex;
    gap: 6px;
    padding: 10px 20px;
    border-bottom: 1px solid var(--border-soft, rgba(255, 255, 255, 0.08));
  }
  .tabs button {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    padding: 6px 12px;
    border-radius: var(--r-sm, 8px);
    border: 1px solid transparent;
    background: transparent;
    color: var(--text-secondary);
    font-size: 12.5px;
    cursor: pointer;
  }
  .tabs button:hover {
    background: var(--panel-hover);
    color: var(--text);
  }
  .tabs button.active {
    background: var(--accent-soft);
    border-color: var(--accent-border);
    color: var(--accent);
    font-weight: 600;
  }
  .err-bar {
    display: flex;
    align-items: center;
    gap: 8px;
    margin: 10px 20px 0;
    padding: 8px 12px;
    border-radius: var(--r-sm, 8px);
    background: var(--danger-soft, rgba(239, 68, 68, 0.14));
    border: 1px solid var(--danger-border, rgba(239, 68, 68, 0.35));
    color: var(--danger-text, #fca5a5);
    font-size: 12px;
  }
  .modal-body {
    flex: 1;
    min-height: 0;
    overflow-y: auto;
    padding: 16px 20px 20px;
    display: flex;
    flex-direction: column;
    gap: 14px;
  }
  .info-box,
  .meta-box {
    padding: 12px 14px;
    border-radius: var(--r-md, 12px);
    background: var(--panel, rgba(255, 255, 255, 0.03));
    border: 1px solid var(--border-soft, rgba(255, 255, 255, 0.08));
    display: flex;
    flex-direction: column;
    gap: 8px;
  }
  .info-row {
    display: flex;
    align-items: center;
    gap: 10px;
    font-size: 12.5px;
  }
  .info-row .k {
    width: 78px;
    flex-shrink: 0;
    color: var(--text-muted);
  }
  .info-row .v {
    min-width: 0;
    display: flex;
    align-items: center;
    gap: 6px;
    flex-wrap: wrap;
  }
  .pill {
    display: inline-flex;
    align-items: center;
    gap: 3px;
    padding: 2px 7px;
    border-radius: 999px;
    font-size: 11px;
    font-weight: 600;
    background: var(--panel-hover, rgba(255, 255, 255, 0.08));
    color: var(--text);
  }
  .pill.subtle {
    font-weight: 500;
    color: var(--text-secondary);
  }
  .pill.accent {
    background: var(--accent-soft);
    color: var(--accent);
  }
  .warn-list {
    display: flex;
    flex-direction: column;
    gap: 4px;
    padding-top: 4px;
  }
  .warn-item {
    display: flex;
    align-items: center;
    gap: 6px;
    font-size: 11.5px;
    color: #fbbf24;
  }
  .drop-grid {
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: 12px;
  }
  .drop-card {
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    gap: 6px;
    padding: 18px 14px;
    border-radius: var(--r-md, 12px);
    border: 1px dashed var(--border, rgba(255, 255, 255, 0.18));
    background: var(--panel, rgba(255, 255, 255, 0.02));
    text-align: center;
    cursor: pointer;
    transition: border-color 150ms ease, background 150ms ease;
  }
  .drop-card:hover,
  .drop-card.over {
    border-color: var(--accent);
    background: var(--accent-soft);
  }
  .drop-card strong {
    font-size: 13px;
  }
  .drop-card span {
    font-size: 11.5px;
    color: var(--text-muted);
  }
  .actions-bar,
  .tr-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    flex-wrap: wrap;
  }
  .lang-pick {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    font-size: 12px;
    color: var(--text-secondary);
  }
  .lang-pick select {
    padding: 4px 8px;
    border-radius: var(--r-sm, 8px);
    border: 1px solid var(--border);
    background: var(--bg);
    color: var(--text);
    font-size: 12px;
  }
  .btn-group {
    display: flex;
    gap: 8px;
  }
  .btn-sm,
  .btn-pri {
    display: inline-flex;
    align-items: center;
    gap: 5px;
    padding: 5px 10px;
    border-radius: var(--r-sm, 8px);
    font-size: 12px;
    cursor: pointer;
    border: 1px solid var(--border);
    background: var(--panel);
    color: var(--text);
  }
  .btn-sm:hover:not(:disabled) {
    background: var(--panel-hover);
  }
  .btn-pri {
    border-color: var(--accent-border);
    background: var(--accent);
    color: #fff;
    font-weight: 600;
  }
  .btn-sm:disabled,
  .btn-pri:disabled {
    opacity: 0.5;
    cursor: not-allowed;
  }
  .meta-box h4 {
    margin: 0;
    font-size: 12px;
    color: var(--text-muted);
    font-weight: 600;
  }
  .meta-grid {
    display: grid;
    grid-template-columns: repeat(2, minmax(0, 1fr));
    gap: 6px 14px;
    font-size: 12px;
  }
  .meta-grid > div {
    display: flex;
    gap: 8px;
    min-width: 0;
  }
  .meta-grid span {
    color: var(--text-muted);
    flex-shrink: 0;
  }
  .meta-grid b {
    font-weight: 500;
    min-width: 0;
  }
  .search-bar {
    display: flex;
    gap: 8px;
  }
  .search-bar input {
    flex: 1;
    padding: 7px 10px;
    border-radius: var(--r-sm, 8px);
    border: 1px solid var(--border);
    background: var(--bg);
    color: var(--text);
    font-size: 12.5px;
  }
  .cand-list {
    display: flex;
    flex-direction: column;
    gap: 8px;
  }
  .cand-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    padding: 9px 12px;
    border-radius: var(--r-sm, 8px);
    background: var(--panel);
    border: 1px solid var(--border-soft);
  }
  .cand-info {
    min-width: 0;
    flex: 1;
  }
  .cand-title {
    display: flex;
    align-items: center;
    gap: 6px;
    font-size: 12.5px;
    font-weight: 550;
  }
  .cand-sub {
    margin-top: 2px;
    font-size: 11px;
    color: var(--text-muted);
  }
  .cand-ops {
    display: flex;
    gap: 6px;
    flex-shrink: 0;
  }
  .tr-list {
    display: flex;
    flex-direction: column;
    gap: 8px;
  }
  .tr-row {
    display: flex;
    align-items: flex-start;
    gap: 10px;
    padding: 8px 10px;
    border-radius: var(--r-sm, 8px);
    background: var(--panel);
    border: 1px solid var(--border-soft);
  }
  .tr-ts {
    font-size: 11px;
    color: var(--text-muted);
    padding-top: 2px;
    width: 58px;
    flex-shrink: 0;
  }
  .tr-fields {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
  .tr-orig {
    font-size: 12.5px;
    color: var(--text);
  }
  .tr-input {
    width: 100%;
    padding: 5px 8px;
    border-radius: 6px;
    border: 1px solid var(--border-soft);
    background: var(--bg);
    color: var(--text);
    font-size: 12px;
  }
  .readonly-note {
    margin: 0;
    font-size: 12px;
    color: var(--text-muted);
  }
  .embed-pre {
    margin: 6px 0 0;
    padding: 10px;
    border-radius: 8px;
    background: var(--bg);
    font-size: 11.5px;
    white-space: pre-wrap;
    color: var(--text-secondary);
  }
  .empty-tip {
    display: flex;
    align-items: center;
    justify-content: center;
    gap: 8px;
    padding: 36px 16px;
    color: var(--text-muted);
    font-size: 12.5px;
    text-align: center;
  }
  .mono {
    font-family: ui-monospace, SFMono-Regular, Consolas, monospace;
    font-size: 11.5px;
  }
  .muted {
    color: var(--text-muted);
    font-size: 12px;
  }
</style>
