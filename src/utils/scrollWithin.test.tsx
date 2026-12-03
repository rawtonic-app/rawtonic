import { expect, it, vi } from 'vitest';
import { scrollWithin } from './scrollWithin';

const rect = (top: number, bottom: number) => ({ top, bottom }) as DOMRect;

it('scrolls the nearest scrolling list only, never the shell around it (SETSCR1)', () => {
  const shell = document.createElement('div');
  shell.style.overflowY = 'hidden';
  const list = document.createElement('div');
  list.style.overflowY = 'auto';
  const option = document.createElement('button');
  list.appendChild(option);
  shell.appendChild(list);
  document.body.appendChild(shell);
  const intoView = vi.fn();
  option.scrollIntoView = intoView;
  list.getBoundingClientRect = () => rect(100, 200);

  option.getBoundingClientRect = () => rect(190, 230);
  scrollWithin(option);
  expect(list.scrollTop).toBe(30);

  option.getBoundingClientRect = () => rect(80, 110);
  scrollWithin(option);
  expect(list.scrollTop).toBe(10);

  expect(shell.scrollTop).toBe(0);
  expect(intoView).not.toHaveBeenCalled();
  shell.remove();
});
