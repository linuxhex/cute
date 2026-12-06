# View Notification Batching - Flow Diagram

## Two Notification Paths

```
┌─────────────────────────────────────────────────────────────────┐
│                        EVENT HANDLING PATH                       │
└─────────────────────────────────────────────────────────────────┘

Event arrives
    ↓
presenter.dispatch_event()
    ↓
EventContext::notify() called (possibly multiple times)
    ↓
Inserts view_id into EventContext.notified HashSet
    ↓
Returns DispatchResult { notified: HashSet<EntityId> }
    ↓
AppContext.handle_non_keybound_event()
    ↓
For each view_id in dispatch_result.notified:
    notify_view_observers(window_id, view_id)
    ↓
window_invalidations[window_id].updated.insert(view_id)
    ↓
flush_effects() (when pending_flushes == 0)
    ↓
update_windows()
    ↓
Invalidation callback: window.request_redraw()
    ↓
Next frame: build_scene()
    ↓
presenter.invalidate() → populates dirty_views HashSet
    ↓
presenter.build_scene()
    ↓
if dirty_views.is_empty() → SKIP LAYOUT
else → full tree layout
    ↓
paint all views


┌─────────────────────────────────────────────────────────────────┐
│                      MODEL OBSERVATION PATH                      │
└─────────────────────────────────────────────────────────────────┘

Model changes
    ↓
emit_event() called
    ↓
Observation callbacks invoked
    ↓
ViewContext::notify() called (possibly multiple times)
    ↓
Pushes Effect::ViewNotification to pending_effects queue
    ↓
flush_effects() processes effects
    ↓
Effect::ViewNotification → notify_view_observers()
    ↓
window_invalidations[window_id].updated.insert(view_id)
    ↓
update_windows()
    ↓
Invalidation callback: window.request_redraw()
    ↓
Next frame: build_scene()
    ↓
(same as above)
```

## Batching Points

```
┌─────────────────────────────────────────────────────────────────┐
│                    BATCHING MECHANISMS                           │
└─────────────────────────────────────────────────────────────────┘

1. EventContext.notified: HashSet<EntityId>
   └─> Deduplicates multiple notify() calls in same event handler

2. window_invalidations[window_id].updated: HashSet<EntityId>
   └─> Deduplicates notifications from both paths

3. pending_flushes counter
   └─> Ensures effects only processed when all operations complete

4. dirty_views: HashSet<EntityId>
   └─> Deduplicates views needing layout

5. Layout skip optimization
   └─> If dirty_views.is_empty(), skip layout entirely
```

## build_scene Loop (Up to 3 Iterations)

```
┌─────────────────────────────────────────────────────────────────┐
│                    BUILD_SCENE LOOP                              │
└─────────────────────────────────────────────────────────────────┘

for iter in 1..=3 {
    ↓
    take_all_invalidations_for_window()
    ↓
    if invalidations.empty && !redraw_requested && iter > 1:
        BREAK
    ↓
    presenter.invalidate(invalidations)
        └─> populates dirty_views
    ↓
    presenter.build_scene()
        ├─> if dirty_views.empty: skip layout
        └─> else: full tree layout + paint
    ↓
    Synthesize MouseMoved event
    ↓
    handle_window_event(synthetic_event)
        └─> May create new invalidations
    ↓
    Loop back if new invalidations exist
}

Purpose: Handle hover state changes after layout
Impact: Can cause multiple layouts per frame (intentional)
```

## Performance Characteristics

```
┌─────────────────────────────────────────────────────────────────┐
│                    PERFORMANCE ANALYSIS                          │
└─────────────────────────────────────────────────────────────────┘

✓ GOOD: Multiple notify() calls are batched
✓ GOOD: Layout is skipped when nothing changed
✓ GOOD: HashSet deduplication at multiple levels

⚠ POTENTIAL CONCERN: Full tree layout on any change
   └─> Any dirty view triggers layout from root
   └─> Could be optimized with partial tree layout

⚠ POTENTIAL CONCERN: build_scene loop iterations
   └─> Can iterate up to 3 times per frame
   └─> Each iteration may do full layout
   └─> Intentional for hover correctness
   └─> Could be optimized by checking if hover actually changed
```
