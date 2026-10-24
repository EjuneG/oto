/**
 * Standalone Cassette v2 — Local-first operator identity.
 * No NetEase account / cookie dependency; all library features are always unlocked.
 */

export const LOCAL_OPERATOR = {
  userId: 1,
  nickname: 'Oto',
  avatarUrl: '/img/icons/menu-color@88.png',
};

export function setCookies() {}

export function getCookie() {
  return 'local-operator';
}

export function removeCookie() {}

export function isLoggedIn() {
  return true;
}

export function isAccountLoggedIn() {
  return true;
}

export function isUsernameLoggedIn() {
  return false;
}

export function isLooseLoggedIn() {
  return true;
}

export function doLogout() {}
