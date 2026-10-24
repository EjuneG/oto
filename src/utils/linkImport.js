/**
 * 「从链接添加」＝ 粘贴 YouTube 等网站的链接，由 yt-dlp 下载音频，存进用户自己的
 * 网易云账号（走云盘接口，见 src/electron/cloudUpload.js），拿到一个真实的网易云
 * 歌曲 ID，于是它能像普通歌一样播放、加进歌单、在别的设备上听。
 *
 * 这里只放主进程和渲染进程共用的纯函数——不能 import electron 或 store，
 * 否则主进程打包会把整个渲染端依赖树拖进来。主进程实现见 src/electron/linkImport.js，
 * 弹窗见 src/components/ModalAddFromLink.vue。
 */

// yt-dlp --progress-template 的输出前缀；主进程逐行解析 stdout 时靠它认进度行
export const PROGRESS_PREFIX = 'CASSETTE_PROGRESS|';
// 标题放最后一段：标题里可能含「|」，解析时把剩余段落 join 回去即可
export const PROGRESS_TEMPLATE =
  'download:' +
  PROGRESS_PREFIX +
  '%(progress.status)s|%(progress._percent_str)s|%(progress.downloaded_bytes)s|' +
  '%(progress.total_bytes)s|%(progress.total_bytes_estimate)s|%(info.title)s';

/**
 * 解析一行 yt-dlp 进度输出。不是进度行返回 null。
 * @returns {{status: string, percent: number|null, downloadedBytes: number|null, totalBytes: number|null, title: string}|null}
 */
export function parseProgressLine(line) {
  if (typeof line !== 'string' || !line.startsWith(PROGRESS_PREFIX)) {
    return null;
  }
  const parts = line.slice(PROGRESS_PREFIX.length).split('|');
  const [status, percentStr, downloaded, total, totalEstimate, ...rest] = parts;
  const toNumber = value => {
    const n = Number(value);
    return value !== undefined && value !== '' && Number.isFinite(n) ? n : null;
  };
  const downloadedBytes = toNumber(downloaded);
  const totalBytes = toNumber(total) ?? toNumber(totalEstimate);

  let percent = parseFloat(percentStr);
  if (!Number.isFinite(percent)) {
    percent =
      downloadedBytes !== null && totalBytes
        ? (downloadedBytes / totalBytes) * 100
        : null;
  }
  if (percent !== null) percent = Math.max(0, Math.min(100, percent));

  return {
    status: status || '',
    percent,
    downloadedBytes,
    totalBytes,
    title: rest.join('|'),
  };
}

function firstNonEmpty(...values) {
  for (const value of values) {
    if (typeof value === 'string' && value.trim()) return value.trim();
  }
  return '';
}

/** yt-dlp info JSON 里最像「歌名」的字段（YouTube Music 会给 track，普通视频只有 title） */
export function pickTitle(info) {
  return firstNonEmpty(info?.track, info?.title) || 'Untitled';
}

/** 最像「歌手」的字段 */
export function pickArtist(info) {
  return firstNonEmpty(
    info?.artist,
    Array.isArray(info?.artists) ? info.artists.join(' / ') : '',
    info?.creator,
    info?.uploader,
    info?.channel
  );
}

const EXTRACTOR_DISPLAY_NAMES = {
  youtube: 'YouTube',
  youtubemusic: 'YouTube Music',
  bilibili: 'Bilibili',
  soundcloud: 'SoundCloud',
  bandcamp: 'Bandcamp',
  niconico: 'Niconico',
  vimeo: 'Vimeo',
};

/** 「专辑」：有真实专辑信息就用，否则拿来源站点名顶上，云盘列表里一眼能认出是从哪来的 */
export function pickAlbum(info) {
  const album = firstNonEmpty(info?.album);
  if (album) return album;
  const extractor = firstNonEmpty(info?.extractor_key, info?.extractor);
  return EXTRACTOR_DISPLAY_NAMES[extractor.toLowerCase()] || extractor || 'Web';
}

/**
 * 上传到云盘时用的文件名。云盘接口在音频没有标签（ID3）时会拿文件名当歌名，
 * 所以这里用歌名而不是视频 ID；只去掉文件系统不认的字符，中文日文照留。
 */
export function uploadFileName(info, ext) {
  const cleaned = pickTitle(info)
    .replace(/[\\/:*?"<>|\x00-\x1f]/g, ' ')
    .replace(/\s+/g, ' ')
    .trim()
    .slice(0, 80)
    .trim();
  const safeExt = String(ext || 'm4a').replace(/^\./, '') || 'm4a';
  return `${cleaned || 'Untitled'}.${safeExt}`;
}
