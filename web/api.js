export class ApiError extends Error {
  constructor(status, message) {
    super(message);
    this.status = status;
  }
}

export async function api(path, { method = 'GET', body } = {}) {
  const headers = { Accept: 'application/json' };
  if (method !== 'GET') headers['X-Requested-With'] = 'phtt';
  const raw = body instanceof Blob;
  if (body !== undefined) headers['Content-Type'] = raw ? body.type : 'application/json';
  let res;
  try {
    res = await fetch(path, {
      method,
      headers,
      body: body === undefined || raw ? body : JSON.stringify(body),
      credentials: 'same-origin',
    });
  } catch {
    throw new ApiError(0, 'Network error. Is the server reachable?');
  }
  const json = (res.headers.get('content-type') ?? '').includes('json');
  if (!res.ok) {
    let message = res.statusText || `Request failed (${res.status})`;
    if (json) {
      try {
        message = (await res.json()).error || message;
      } catch {
        /* keep the status text */
      }
    }
    throw new ApiError(res.status, message);
  }
  return json && res.status !== 204 ? res.json() : null;
}
