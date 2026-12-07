// ABOUTME: Verifies the authenticated owner and private audience before progress publication.
// ABOUTME: Keeps identity checks separate from network operations for direct behavioral tests.
import { createHash } from 'node:crypto';
import { packages, milestoneDefinitions, snapshot } from './model.mjs';

export function buildSnapshot(specification, requirementsText, statusText) {
  const { task_states, milestone_states, ...facts } = JSON.parse(statusText);
  return snapshot({
    ...facts,
    tasks: packages(specification, task_states),
    milestones: milestoneDefinitions(specification).map(gate => ({...gate, ...milestone_states[gate.id]})),
    requirement_count: JSON.parse(requirementsText).requirements.length,
    source_digest: createHash('sha256').update(specification).update(requirementsText).update(statusText).digest('hex'),
  });
}

export function withBrowserVerification(current, timestamp) {
  const title = 'Live dashboard checks passed';
  const detail = 'Published desktop and mobile views, filters, and milestone evidence pass real Chromium checks. The live connection is open.';
  return {...current, updated_at:timestamp, activity:[{title, detail}, ...current.activity]};
}

export function verifyMetadata(metadata, identity, slug) {
  const account = identity.account ?? identity.login;
  const capabilities = metadata.capabilities;
  if (typeof account !== 'string' || !account || identity.admin_view === true
      || metadata.slug !== slug || metadata.kind !== 'page'
      || metadata.owner !== account || metadata.visibility !== 'private'
      || capabilities?.role !== 'owner' || capabilities.source !== 'ownership'
      || capabilities.publish !== true || capabilities.write_data !== true) {
    throw new Error('Artifact ownership, kind, or private visibility does not match. No further write is allowed.');
  }
}
