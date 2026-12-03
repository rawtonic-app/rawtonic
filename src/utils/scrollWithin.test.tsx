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

it('moves a list and the pane around it in one call, not the hidden shell', () => {
  const shell = document.createElement('div');
  shell.style.overflowY = 'hidden';
  const pane = document.createElement('div');
  pane.style.overflowY = 'auto';
  const list = document.createElement('div');
  list.style.overflowY = 'auto';
  const option = document.createElement('button');
  list.appendChild(option);
  pane.appendChild(list);
  shell.appendChild(pane);
  document.body.appendChild(shell);
  pane.getBoundingClientRect = () => rect(0, 300);
  list.getBoundingClientRect = () => rect(250, 450);
  option.getBoundingClientRect = () => rect(400, 440);
  scrollWithin(option);
  expect(list.scrollTop).toBe(0);
  expect(pane.scrollTop).toBe(140);
  expect(shell.scrollTop).toBe(0);
  shell.remove();
});

it('also reveals the option inside a scrolling pane around the list, not the hidden shell', () => {
  const shell = document.createElement('div');
  shell.style.overflowY = 'hidden';
  const pane = document.createElement('div');
  pane.style.overflowY = 'auto';
  const option = document.createElement('button');
  pane.appendChild(option);
  shell.appendChild(pane);
  document.body.appendChild(shell);
  pane.getBoundingClientRect = () => rect(0, 300);
  option.getBoundingClientRect = () => rect(280, 340);
  scrollWithin(option);
  expect(pane.scrollTop).toBe(40);
  expect(shell.scrollTop).toBe(0);
  shell.remove();
});
