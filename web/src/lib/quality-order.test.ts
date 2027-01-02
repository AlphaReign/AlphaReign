import assert from 'node:assert/strict'
import { test } from 'node:test'
import { withQuality } from './quality-order.ts'

const all = ['Bluray-2160p', 'WEB-2160p', 'Bluray-1080p', 'WEB-1080p', 'HDTV-720p']

test('ticking a quality keeps the order the person gave the others', () => {
  // The smaller ones are wanted first here.
  const own = ['WEB-1080p', 'Bluray-1080p', 'Bluray-2160p']
  assert.deepEqual(withQuality(own, 'HDTV-720p', true, all), [...own, 'HDTV-720p'])
  assert.deepEqual(withQuality(own, 'WEB-2160p', true, all), ['WEB-2160p', ...own])
  assert.deepEqual(withQuality(own, 'Bluray-1080p', false, all), ['WEB-1080p', 'Bluray-2160p'])
  assert.deepEqual(withQuality(own, 'WEB-1080p', true, all), own)
})

test('a new profile gets the own order of the server, however the boxes are ticked', () => {
  const ticked = ['WEB-1080p', 'Bluray-2160p', 'HDTV-720p', 'Bluray-1080p']
  const order = ticked.reduce<string[]>((chosen, one) => withQuality(chosen, one, true, all), [])
  assert.deepEqual(order, ['Bluray-2160p', 'Bluray-1080p', 'WEB-1080p', 'HDTV-720p'])
})
