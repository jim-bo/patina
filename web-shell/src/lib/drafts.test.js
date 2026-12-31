import assert from "node:assert/strict";
import test from "node:test";
import { hasUnsentDrafts } from "./drafts.js";

test("empty and whitespace-only drafts do not prompt before reload", () => {
  assert.equal(hasUnsentDrafts([]), false);
  assert.equal(hasUnsentDrafts([{ text: "", about: null }]), false);
  assert.equal(hasUnsentDrafts([{ text: "   \n\t  ", about: null }]), false);
  assert.equal(hasUnsentDrafts([{ replying: "n1", amending: null, answers: { q1: "  " } }]), false);
});

test("untouched or cleared finding edits do not prompt, changed edits do", () => {
  assert.equal(hasUnsentDrafts([{ replying: null, amending: ["f1", "Agent finding", "Agent finding"], answers: {} }]), false);
  assert.equal(hasUnsentDrafts([{ replying: null, amending: ["f1", "   ", "Agent finding"], answers: {} }]), false);
  assert.equal(hasUnsentDrafts([{ replying: null, amending: ["f1", "Revised finding", "Agent finding"], answers: {} }]), true);
});

test("half-written note, reply, amendment, or answer prompts before reload", () => {
  assert.equal(hasUnsentDrafts([{ text: "Check margin", about: null }]), true);
  assert.equal(hasUnsentDrafts([{ text: "", about: null }, { text: "Reply text", about: null }]), true);
  assert.equal(hasUnsentDrafts([{ replying: null, amending: ["f1", "Revised finding", "Original"], answers: {} }]), true);
  assert.equal(hasUnsentDrafts([{ replying: null, amending: null, answers: { q1: "Yes, invasive" } }]), true);
});

test("cleared drafts stop prompting", () => {
  const note = { text: "Draft note", about: null };
  const state = { replying: null, amending: ["f1", "Edited", "Original"], answers: { q1: "Answer" } };
  assert.equal(hasUnsentDrafts([note, state]), true);
  note.text = "";
  state.amending = null;
  state.answers.q1 = "";
  assert.equal(hasUnsentDrafts([note, state]), false);
});
