import { expect, it } from 'vitest';
import { createComponents, kindOf } from './maskKinds';
import { SKY_VERSION } from './maskUtils';

it('a new Sky selection carries the current Select Sky version', () => {
  const [component] = createComponents('sky', { width: 100, height: 80 });
  expect(component.type).toBe('ai-sky');
  expect(component.parameters).toEqual({ maskDataBase64: null, grow: 0, feather: 0, skyVersion: SKY_VERSION });
  expect(SKY_VERSION).toBe(2);
  expect(kindOf(component)).toBe('sky');
});
