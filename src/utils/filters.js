import dayjs from 'dayjs';
import duration from 'dayjs/plugin/duration';
import relativeTime from 'dayjs/plugin/relativeTime';
import { locale } from '@/locale';

dayjs.extend(duration);
dayjs.extend(relativeTime);

export function formatTime(Milliseconds, format = 'HH:MM:SS') {
  if (!Milliseconds) return '';

  if (format === 'HH:MM:SS') {
    const totalSeconds = Math.max(0, Math.floor(Milliseconds / 1000));
    const hours = Math.floor(totalSeconds / 3600);
    const mins = Math.floor((totalSeconds % 3600) / 60);
    const seconds = String(totalSeconds % 60).padStart(2, '0');
    return hours > 0
      ? `${hours}:${String(mins).padStart(2, '0')}:${seconds}`
      : `${mins}:${seconds}`;
  } else if (format === 'Human') {
    const time = dayjs.duration(Milliseconds);
    const hours = time.hours().toString();
    const mins = time.minutes().toString();
    let hoursUnit, minitesUnit;
    switch (locale.locale) {
      case 'zh-CN':
        hoursUnit = '小时';
        minitesUnit = '分钟';
        break;
      case 'zh-TW':
        hoursUnit = '小時';
        minitesUnit = '分鐘';
        break;
      default:
        hoursUnit = 'hr';
        minitesUnit = 'min';
        break;
    }
    return hours !== '0'
      ? `${hours} ${hoursUnit} ${mins} ${minitesUnit}`
      : `${mins} ${minitesUnit}`;
  }
}

export function formatDate(timestamp, format = 'MMM D, YYYY') {
  if (!timestamp) return '';
  if (locale.locale === 'zh-CN') format = 'YYYY年MM月DD日';
  else if (locale.locale === 'zh-TW') format = 'YYYY年MM月DD日';
  return dayjs(timestamp).format(format);
}

export function formatAlbumType(type, album) {
  if (!type) return '';
  if (type === 'EP/Single') {
    return album.size === 1 ? 'Single' : 'EP';
  } else if (type === 'Single') {
    return 'Single';
  } else if (type === '专辑') {
    return 'Album';
  } else {
    return type;
  }
}

export function handleCoverError(event) {
  const img = event?.target;
  if (img && !img.src.endsWith('/img/cover-blank.svg')) {
    img.src = '/img/cover-blank.svg';
  }
}

const OTO_COVER_PREFIX_RE =
  /^(?:otocover:\/\/localhost\/|https?:\/\/otocover\.localhost\/)/;

/**
 * Resolve the active Tauri custom-protocol base URL for `otocover`:
 * - Linux / macOS / iOS: `otocover://localhost/`
 * - Windows (WebView2) / Android: `http://otocover.localhost/` (or `https://otocover.localhost/` when `useHttpsScheme` is enabled)
 *
 * Delegates to Tauri's injected `convertFileSrc('', 'otocover')` so it always matches
 * the exact `osName` and `protocolScheme` compiled into the webview.
 */
export function getTauriCoverBase() {
  if (typeof window !== 'undefined') {
    const convert =
      window.__TAURI_INTERNALS__?.convertFileSrc ||
      window.__TAURI__?.core?.convertFileSrc;
    if (typeof convert === 'function') {
      try {
        const base = convert('', 'otocover');
        if (typeof base === 'string' && base.length > 0) {
          return base.endsWith('/') ? base : `${base}/`;
        }
      } catch {
        // Fall through to runtime heuristics
      }
    }
    const loc = window.location;
    if (
      loc &&
      typeof loc.hostname === 'string' &&
      loc.hostname.endsWith('.localhost')
    ) {
      const scheme = loc.protocol === 'https:' ? 'https' : 'http';
      return `${scheme}://otocover.localhost/`;
    }
  }
  if (typeof navigator !== 'undefined') {
    const ua = navigator.userAgent || '';
    const platform = navigator.platform || '';
    if (/windows|android/i.test(ua) || /win/i.test(platform)) {
      return 'http://otocover.localhost/';
    }
  }
  return 'otocover://localhost/';
}

/**
 * Append a `?w=<px>` (or `&w=<px>`) thumbnail width query parameter ONLY to
 * Oto cover proxy URLs (`otocover://`, `http(s)://otocover.localhost/`, `/__oto/cover/`).
 * Never mutates static `/img/...`, `data:`, `blob:`, `asset:`, or external URLs,
 * and never duplicates an existing `w=` or `size=` parameter.
 */
export function withCoverWidth(url, w) {
  if (!url || typeof url !== 'string') return url;
  const width = Math.round(Number(w));
  if (!Number.isFinite(width) || width <= 0) return url;
  const isOtoCover =
    url.startsWith('otocover://') ||
    url.startsWith('http://otocover.localhost/') ||
    url.startsWith('https://otocover.localhost/') ||
    url.startsWith('/__oto/cover/');
  if (!isOtoCover) return url;

  const hashIdx = url.indexOf('#');
  const base = hashIdx === -1 ? url : url.slice(0, hashIdx);
  const hash = hashIdx === -1 ? '' : url.slice(hashIdx);
  const qIdx = base.indexOf('?');
  if (qIdx !== -1) {
    const query = base.slice(qIdx + 1);
    if (/(?:^|&)(?:w|size)=/.test(query)) {
      return url;
    }
    return `${base}&w=${width}${hash}`;
  }
  return `${base}?w=${width}${hash}`;
}

export function resizeImage(imgUrl, size = 512) {
  if (!imgUrl || typeof imgUrl !== 'string') return '/img/cover-blank.svg';
  const trimmed = imgUrl.trim();
  if (!trimmed || trimmed.includes('126.net')) return '/img/cover-blank.svg';
  const inTauri = Boolean(
    typeof window !== 'undefined' &&
      (window.__TAURI__ || window.__TAURI_INTERNALS__)
  );
  if (OTO_COVER_PREFIX_RE.test(trimmed)) {
    const rest = trimmed.replace(OTO_COVER_PREFIX_RE, '');
    if (!inTauri) {
      return withCoverWidth(`/__oto/cover/${rest}`, size);
    }
    return withCoverWidth(`${getTauriCoverBase()}${rest}`, size);
  }
  if (trimmed.startsWith('/__oto/cover/')) {
    return withCoverWidth(trimmed, size);
  }
  if (
    (trimmed.startsWith('/') && !trimmed.startsWith('//')) ||
    trimmed.startsWith('asset:') ||
    trimmed.startsWith('data:') ||
    trimmed.startsWith('blob:')
  ) {
    return trimmed;
  }
  let httpsImgUrl = trimmed;
  if (httpsImgUrl.startsWith('//')) {
    httpsImgUrl = 'https:' + httpsImgUrl;
  } else if (httpsImgUrl.startsWith('http://')) {
    httpsImgUrl = 'https://' + httpsImgUrl.slice(7);
  }
  if (
    httpsImgUrl.includes('googleusercontent.com') &&
    /=w\d+-h\d+/.test(httpsImgUrl)
  ) {
    httpsImgUrl = httpsImgUrl.replace(/=w\d+-h\d+/, `=w${size}-h${size}`);
  } else if (
    httpsImgUrl.includes('mzstatic.com') &&
    /\d+x\d+bb/.test(httpsImgUrl)
  ) {
    httpsImgUrl = httpsImgUrl.replace(/\d+x\d+bb/, `${size}x${size}bb`);
  }
  if (inTauri) {
    return withCoverWidth(
      `${getTauriCoverBase()}remote?url=${encodeURIComponent(httpsImgUrl)}`,
      size
    );
  }
  return withCoverWidth(
    `/__oto/cover/remote?url=${encodeURIComponent(httpsImgUrl)}`,
    size
  );
}

export function formatPlayCount(count) {
  if (!count) return '';
  if (locale.locale === 'zh-CN') {
    if (count > 100000000) {
      return `${Math.floor((count / 100000000) * 100) / 100}亿`; // 2.32 亿
    }
    if (count > 100000) {
      return `${Math.floor((count / 10000) * 10) / 10}万`; // 232.1 万
    }
    if (count > 10000) {
      return `${Math.floor((count / 10000) * 100) / 100}万`; // 2.3 万
    }
    return count;
  } else if (locale.locale === 'zh-TW') {
    if (count > 100000000) {
      return `${Math.floor((count / 100000000) * 100) / 100}億`; // 2.32 億
    }
    if (count > 100000) {
      return `${Math.floor((count / 10000) * 10) / 10}萬`; // 232.1 萬
    }
    if (count > 10000) {
      return `${Math.floor((count / 10000) * 100) / 100}萬`; // 2.3 萬
    }
    return count;
  } else {
    if (count > 10000000) {
      return `${Math.floor((count / 1000000) * 10) / 10}M`; // 233.2M
    }
    if (count > 1000000) {
      return `${Math.floor((count / 1000000) * 100) / 100}M`; // 2.3M
    }
    if (count > 1000) {
      return `${Math.floor((count / 1000) * 100) / 100}K`; // 233.23K
    }
    return count;
  }
}

export function toHttps(url) {
  if (!url) return '';
  return url.replace(/^http:/, 'https:');
}
