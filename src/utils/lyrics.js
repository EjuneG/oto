export function lyricParser(lrc) {
  const lyric = parseLyric(lrc?.lrc?.lyric || '', { allowPlainFallback: true });
  const isPlainMain = lyric.length > 0 && lyric.every(l => l.time < 0);
  return {
    lyric,
    tlyric: parseLyric(lrc?.tlyric?.lyric || '', {
      allowPlainFallback: isPlainMain,
      skipSlashPlaceholder: !isPlainMain,
      preserveSlashPlaceholder: isPlainMain,
    }),
    romalyric: parseLyric(lrc?.romalrc?.lyric || '', {
      skipSlashPlaceholder: true,
    }),
    lyricuser: lrc?.lyricUser,
    transuser: lrc?.transUser,
  };
}

// regexr.com/6e52n
const extractLrcRegex =
  /^(?<lyricTimestamps>(?:\[.+?\])+)(?!\[)(?<content>.+)$/gm;
const extractTimestampRegex =
  /\[(?<min>\d+):(?<sec>\d+)(?:\.|:)*(?<ms>\d+)*\]/g;
const lrcMetaTagRegex = /^\[[a-zA-Z]+:.*\]$/;
const leadingTimestampsRegex = /^(?:\[\d+:\d+(?:[.:]\d+)?\])+\s*/;

/**
 * @typedef {{time: number, rawTime: string, content: string}} ParsedLyric
 */

/**
 * Parse the lyric string.
 *
 * @param {string} lrc The `lrc` input.
 * @param {{allowPlainFallback?: boolean, skipSlashPlaceholder?: boolean}} [options]
 * @returns {ParsedLyric[]} The parsed lyric.
 * @example parseLyric("[00:00.00] Hello, World!\n[00:00.10] Test\n");
 */
function parseLyric(lrc, options = {}) {
  const {
    allowPlainFallback = false,
    skipSlashPlaceholder = false,
    preserveSlashPlaceholder = false,
  } = options;

  /**
   * A sorted list of parsed lyric and its timestamp.
   *
   * @type {ParsedLyric[]}
   * @see binarySearch
   */
  const parsedLyrics = [];

  if (!lrc || !lrc.trim()) {
    return parsedLyrics;
  }

  /**
   * Find the appropriate index to push our parsed lyric.
   * @param {ParsedLyric} lyric
   */
  const binarySearch = lyric => {
    let time = lyric.time;

    let low = 0;
    let high = parsedLyrics.length - 1;

    while (low <= high) {
      const mid = Math.floor((low + high) / 2);
      const midTime = parsedLyrics[mid].time;
      if (midTime <= time) {
        low = mid + 1;
      } else {
        high = mid - 1;
      }
    }

    return low;
  };

  for (const line of lrc.trim().matchAll(extractLrcRegex)) {
    const { lyricTimestamps, content } = line.groups;
    const cleaned = trimContent(content);
    if (skipSlashPlaceholder && cleaned === '//') {
      continue;
    }

    for (const timestamp of lyricTimestamps.matchAll(extractTimestampRegex)) {
      const { min, sec, ms } = timestamp.groups;
      const validMs = ms ? ms.padEnd(2, '0').slice(0, 2) : '00';
      const rawTime = `[${min.padStart(2, '0')}:${sec.padStart(
        2,
        '0'
      )}.${validMs}]`;
      const time = Number(min) * 60 + Number(sec) + Number(validMs) * 0.01;

      /** @type {ParsedLyric} */
      const parsedLyric = { rawTime, time, content: cleaned };
      parsedLyrics.splice(binarySearch(parsedLyric), 0, parsedLyric);
    }
  }

  if (allowPlainFallback && parsedLyrics.length < 2) {
    const plainLines = lrc
      .split(/\r?\n/)
      .map(line => line.trim())
      .filter(line => line.length > 0 && !lrcMetaTagRegex.test(line))
      .map(line => line.replace(leadingTimestampsRegex, '').trim())
      .filter(line => line.length > 0);

    if (plainLines.length > parsedLyrics.length) {
      return plainLines.map(content => ({
        rawTime: '',
        time: -1,
        content: preserveSlashPlaceholder && content === '//' ? '' : content,
      }));
    }
  }

  return parsedLyrics;
}

/**
 * @param {string} content
 * @returns {string}
 */
function trimContent(content) {
  let t = content.trim();
  return t.length < 1 ? content : t;
}

/**
 * @param {string} lyric
 */
export async function copyLyric(lyric) {
  const textToCopy = lyric;
  if (navigator.clipboard && navigator.clipboard.writeText) {
    try {
      await navigator.clipboard.writeText(textToCopy);
    } catch (err) {
      alert('复制失败，请手动复制！');
    }
  } else {
    const tempInput = document.createElement('textarea');
    tempInput.value = textToCopy;
    tempInput.style.position = 'absolute';
    tempInput.style.left = '-9999px';
    document.body.appendChild(tempInput);
    tempInput.select();
    try {
      document.execCommand('copy');
    } catch (err) {
      alert('复制失败，请手动复制！');
    }
    document.body.removeChild(tempInput);
  }
}
