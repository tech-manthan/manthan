import { afterEach, describe, expect, it } from 'vitest';
import { detectBase, isPlainBase, normaliseBase } from './base';

function doc(meta: string | null): Document {
  document.head.innerHTML = '';
  if (meta !== null) {
    const m = document.createElement('meta');
    m.setAttribute('name', 'manthan-base');
    m.setAttribute('content', meta);
    document.head.appendChild(m);
  }
  return document;
}

afterEach(() => {
  document.head.innerHTML = '';
});

describe('base path', () => {
  it('reads the meta tag the gateway sets first', () => {
    expect(detectBase(doc('/ui'), `${location.origin}/whatever/assets/index.js`)).toBe('/ui');
    expect(detectBase(doc('/console/'), `${location.origin}/x/assets/index.js`)).toBe('/console');
  });

  it('falls back to the folder above the bundle when the meta is empty or missing', () => {
    expect(detectBase(doc(''), `${location.origin}/ui/assets/index-abc.js`)).toBe('/ui');
    expect(detectBase(doc(null), `${location.origin}/a/b/assets/index-abc.js`)).toBe('/a/b');
  });

  it('ignores a meta value that is not a plain path', () => {
    expect(detectBase(doc('https://evil.example/ui'), `${location.origin}/ui/assets/i.js`)).toBe('/ui');
    expect(detectBase(doc('//evil.example'), `${location.origin}/ui/assets/i.js`)).toBe('/ui');
    expect(detectBase(doc('/ui/../x'), `${location.origin}/ui/assets/i.js`)).toBe('/ui');
  });

  it('ignores a module URL on another origin', () => {
    expect(detectBase(doc(null), 'https://cdn.example/ui/assets/i.js')).toBe('');
  });

  it('normalises', () => {
    expect(normaliseBase('ui/')).toBe('/ui');
    expect(normaliseBase('/')).toBe('');
    expect(isPlainBase('/ui')).toBe(true);
    expect(isPlainBase('/u i')).toBe(false);
  });
});
