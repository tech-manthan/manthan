// Run code and MCP connectors in the chat: the tools menu, the output of a run with its files,
// and the card that asks before a connector tool runs.
import { describe, expect, it, vi } from 'vitest';
import { render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { Composer, type ComposerProps } from './Composer';
import { ToolLine } from './Message';
import type { Part } from '../lib/api/types';

function composer(over: Partial<ComposerProps> = {}) {
  const props: ComposerProps = {
    onSend: vi.fn(),
    busy: false,
    placeholder: 'Message the assistant',
    tools: [],
    uploads: false,
    slash: false,
    voice: 'off',
    ...over,
  };
  render(<Composer {...props} />);
  return props;
}

describe('the tools menu', () => {
  it('lists Run code and the connectors the person may use, and sends the chosen ones', async () => {
    const p = composer({
      tools: ['run_code', 'mcp:docs', 'mcp:crm'],
      connectors: [
        { name: 'docs', title: 'Company docs', tools: 3 },
        { name: 'crm', title: 'CRM', tools: 1 },
      ],
    });
    await userEvent.click(screen.getByRole('button', { name: 'Tools' }));
    expect(screen.getByText('Run Python or JavaScript in a sandbox without network')).toBeTruthy();
    expect(screen.getByText('Connector with 1 tool; asks before changing anything')).toBeTruthy();
    await userEvent.click(screen.getByRole('switch', { name: 'Run code' }));
    await userEvent.click(screen.getByRole('switch', { name: 'Company docs' }));
    await userEvent.type(screen.getByRole('textbox', { name: 'Message' }), 'Sum it{Enter}');
    expect(p.onSend).toHaveBeenCalledWith({ text: 'Sum it', file_ids: [], tools: ['run_code', 'mcp:docs'] });
  });

  it('turns a tool off again', async () => {
    const p = composer({ tools: ['run_code'] });
    await userEvent.click(screen.getByRole('button', { name: 'Tools' }));
    const sw = screen.getByRole('switch', { name: 'Run code' });
    await userEvent.click(sw);
    await userEvent.click(sw);
    await userEvent.type(screen.getByRole('textbox', { name: 'Message' }), 'Hi{Enter}');
    expect(p.onSend).toHaveBeenCalledWith({ text: 'Hi', file_ids: [], tools: [] });
  });
});

describe('run code results', () => {
  const run: Part = {
    type: 'tool',
    id: 'call_1',
    name: 'run_code',
    arguments: { language: 'python', code: 'print(42)' },
    status: 'done',
    summary: 'ran python in 0.3 s',
    exit_code: 0,
    stdout: '42\n',
    stderr: 'warning: slow\n',
    files: [
      { name: 'result.csv', size: 4, media_type: 'text/csv', data_base64: 'YSxiCg==' },
      { name: 'big.bin', size: 9000000, media_type: 'application/octet-stream', data_base64: null },
    ],
  };

  it('shows stdout, stderr and the files as downloads', () => {
    render(<ToolLine tool={run} />);
    expect(screen.getByText('Run code')).toBeTruthy();
    expect(screen.getByText('ran python in 0.3 s')).toBeTruthy();
    expect(screen.getByLabelText('Output').textContent).toBe('42\n');
    expect(screen.getByLabelText('Errors').textContent).toBe('warning: slow\n');
    const link = screen.getByRole('link', { name: /result\.csv/ });
    expect(link.getAttribute('href')).toBe('data:text/csv;base64,YSxiCg==');
    expect(link.getAttribute('download')).toBe('result.csv');
    expect(screen.getByText(/not returned/)).toBeTruthy();
  });

  it('says when a run was stopped at the time limit or failed', () => {
    render(<ToolLine tool={{ ...run, files: [], stdout: '', stderr: '', timed_out: true, exit_code: null, summary: 'stopped at the time limit' }} />);
    expect(screen.getByText('Stopped at the time limit.')).toBeTruthy();
  });

  it('shows no output while running', () => {
    render(<ToolLine tool={{ type: 'tool', id: 'c', name: 'run_code', status: 'running', arguments: { language: 'javascript' } }} />);
    expect(screen.getByText('javascript')).toBeTruthy();
    expect(screen.queryByLabelText('Output')).toBeNull();
  });
});

describe('connector tools', () => {
  const waiting: Part = {
    type: 'tool',
    id: 'call_9',
    name: 'crm__delete_contact',
    arguments: { id: 42 },
    status: 'waiting',
    connector: 'crm',
    connector_title: 'CRM',
    tool: 'delete_contact',
  };

  it('asks before a tool runs and sends Allow once', async () => {
    const decide = vi.fn();
    render(<ToolLine tool={waiting} onDecide={decide} />);
    expect(screen.getByRole('group', { name: 'Allow this tool call?' })).toBeTruthy();
    expect(screen.getByText('CRM wants to run delete_contact')).toBeTruthy();
    expect(screen.getByLabelText('What it will send').textContent).toContain('"id": 42');
    await userEvent.click(screen.getByRole('button', { name: 'Allow once' }));
    expect(decide).toHaveBeenCalledWith('allow');
    expect((screen.getByRole('button', { name: 'Deny' }) as HTMLButtonElement).disabled).toBe(true);
  });

  it('sends Deny', async () => {
    const decide = vi.fn();
    render(<ToolLine tool={waiting} onDecide={decide} />);
    await userEvent.click(screen.getByRole('button', { name: 'Deny' }));
    expect(decide).toHaveBeenCalledWith('deny');
  });

  it('cannot be answered once the answer is stored', () => {
    render(<ToolLine tool={waiting} />);
    expect((screen.getByRole('button', { name: 'Allow once' }) as HTMLButtonElement).disabled).toBe(true);
  });

  it('shows a call that ran and one that was not allowed', () => {
    render(
      <>
        <ToolLine tool={{ ...waiting, id: 'a', status: 'done', summary: 'CRM · delete_contact' }} />
        <ToolLine tool={{ ...waiting, id: 'b', status: 'denied', summary: 'not allowed' }} />
      </>,
    );
    expect(screen.getAllByText('CRM · delete_contact').length).toBeGreaterThan(0);
    expect(screen.getByText('Not allowed')).toBeTruthy();
  });
});
