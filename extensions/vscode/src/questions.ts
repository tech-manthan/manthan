// Questions from the agent (`ask_user`) and MCP elicitation: what to offer and how answers are
// shaped. Pure.

import type { InputRequest, InputResponse } from './protocol.ts';

/** A quick pick item for a question. */
export interface QuestionChoice {
  label: string;
  description?: string;
  answer: 'option' | 'text' | 'decline';
  value: string;
}

/** The fixed answers of a question plus "type an answer" and "decline"; empty for free text. */
export function choicesForQuestion(request: InputRequest): QuestionChoice[] {
  const options = request.options ?? [];
  if (options.length === 0) return [];
  return [
    ...options.map((o): QuestionChoice => ({ label: o, answer: 'option', value: o })),
    { label: '$(edit) Type another answer...', answer: 'text', value: '' },
    { label: '$(close) Decline to answer', answer: 'decline', value: '' },
  ];
}

/** A free-text answer (the content is the text itself, a JSON string). */
export function answerFromText(text: string): InputResponse {
  return { type: 'accept', content: text };
}

/** One field of an MCP elicitation form (a flat object of primitive properties). */
export interface Field {
  name: string;
  title: string;
  type: 'string' | 'number' | 'integer' | 'boolean';
  required: boolean;
  choices?: string[];
}

/** The fields of an elicitation schema; undefined when there is no usable schema. */
export function elicitationFields(schema: unknown): Field[] | undefined {
  if (typeof schema !== 'object' || schema === null) return undefined;
  const s = schema as { properties?: Record<string, unknown>; required?: unknown };
  if (!s.properties || typeof s.properties !== 'object') return undefined;
  const required = new Set(Array.isArray(s.required) ? s.required.filter((r): r is string => typeof r === 'string') : []);
  const fields: Field[] = [];
  for (const [name, raw] of Object.entries(s.properties)) {
    const p = (typeof raw === 'object' && raw !== null ? raw : {}) as Record<string, unknown>;
    const t = p.type;
    const type = t === 'number' || t === 'integer' || t === 'boolean' ? t : 'string';
    const title = [typeof p.title === 'string' ? p.title : name, typeof p.description === 'string' ? p.description : ''].filter(Boolean).join(': ');
    const field: Field = { name, title: required.has(name) ? title : `${title} (optional)`, type, required: required.has(name) };
    if (Array.isArray(p.enum)) field.choices = p.enum.map(String);
    else if (type === 'boolean') field.choices = ['true', 'false'];
    fields.push(field);
  }
  return fields.length > 0 ? fields : undefined;
}

/** Reads one field's text; `error` says what is wrong, `value` is undefined for an empty optional field. */
export function fieldValue(field: Field, raw: string): { value?: unknown; error?: string } {
  const text = raw.trim();
  if (text === '') return field.required ? { error: 'An answer is needed.' } : {};
  switch (field.type) {
    case 'boolean':
      if (text === 'true' || text === 'false') return { value: text === 'true' };
      return { error: 'Answer true or false.' };
    case 'integer': {
      const n = Number(text);
      return Number.isInteger(n) ? { value: n } : { error: 'A whole number is needed.' };
    }
    case 'number': {
      const n = Number(text);
      return Number.isFinite(n) ? { value: n } : { error: 'A number is needed.' };
    }
    default:
      if (field.choices && !field.choices.includes(text)) return { error: `One of: ${field.choices.join(', ')}` };
      return { value: raw };
  }
}
