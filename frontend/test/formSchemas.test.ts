import { describe, expect, it } from 'vitest';

import {
  createBooruCredentialSchema,
  toBooruCredentialUpdatePayload
} from '../src/features/booru-sites/formSchemas';

describe('booru form schemas', () => {
  it('keeps credential-row fields optional but trims saved values', () => {
    const result = createBooruCredentialSchema('username+apikey').safeParse({
      username: '  demo  ',
      apiKey: '  token  ',
      cookieA: '',
      cookieB: ''
    });

    expect(result.success).toBe(true);
    if (!result.success) {
      return;
    }

    expect(toBooruCredentialUpdatePayload(result.data)).toEqual({
      username: 'demo',
      apiKey: 'token'
    });
  });

  it('omits blank secrets so saving one does not wipe the other', () => {
    const result = createBooruCredentialSchema('userid+apikey').safeParse({
      username: '42',
      apiKey: '',
      sessionCookie: 'user_id=42; pass_hash=abc',
      cookieA: '',
      cookieB: ''
    });

    expect(result.success).toBe(true);
    if (!result.success) {
      return;
    }

    const payload = toBooruCredentialUpdatePayload(result.data);
    // Cookie typed, API key left blank → only the cookie is sent; the backend
    // keeps the stored API key because apiKey is absent from the payload.
    expect(payload).toEqual({
      username: '42',
      sessionCookie: 'user_id=42; pass_hash=abc'
    });
    expect('apiKey' in payload).toBe(false);
  });

  it('requires FurAffinity cookie a and b together when updating', () => {
    const result = createBooruCredentialSchema(
      'username+session-cookie'
    ).safeParse({
      username: 'demo',
      apiKey: '',
      sessionCookie: '',
      cookieA: 'account',
      cookieB: ''
    });

    expect(result.success).toBe(false);
    if (!result.success) {
      expect(result.error.issues.map((issue) => issue.message)).toContain(
        'Cookie a and Cookie b must be entered together'
      );
    }
  });

  it('combines FurAffinity update fields without exposing the storage format', () => {
    const result = createBooruCredentialSchema(
      'username+session-cookie'
    ).safeParse({
      username: 'demo',
      apiKey: '',
      sessionCookie: '',
      cookieA: ' account ',
      cookieB: ' session '
    });

    expect(result.success).toBe(true);
    if (result.success) {
      expect(
        toBooruCredentialUpdatePayload(
          result.data,
          'username+session-cookie'
        )
      ).toEqual({
        username: 'demo',
        sessionCookie: 'a=account; b=session'
      });
    }
  });
});
