# View Notification Batching Analysis

## Executive Summary

**The notification batching system is already correctly implemented.** Multiple `ctx.notify()` calls within a single event handler result in only ONE re-layout, not multiple re-layouts.

## Current Architecture

### Notification Flow

```
1. Event Handler Calls ctx.notify()
   ↓
2. ViewContext::notify() pushes Effect::ViewNotification to pending_effects queue
   ↓
3. Event handler completes, returns DispatchResult with notified HashSet
   ↓
4. AppContext processes DispatchResult:
   - For each view_id in dispatch_result.notified:
     - Calls notify_view_observers(window_id, view_id)
     - This inserts view_id into window_invalidations[window_id].updated HashSet
   ↓
5. Actions dispatched during event handling:
   - Each action increments pending_flushes
   - Each action calls flush_effects() when done
   - flush_effects() only processes when pending_flushes reaches 0
   ↓
6. flush_effects() processes all pending effects:
   - ViewNotification effects call notify_view_observers()
   - This populates window_invalidations[window_id].updated HashSet
   ↓
7. update_windows() is called ONCE after all effects flushed:
   - For each window with invalidations:
     - Calls the invalidation callback
     - Callback calls window.request_redraw()
   ↓
8. Next frame: build_scene() is called:
   - Takes all invalidations via take_all_invalidations_for_window()
   - Calls presenter.invalidate() which populates dirty_views HashSet
   - Calls presenter.build_scene() which:
     - Checks if dirty_views.is_empty() - if so, SKIPS layout entirely
     - Otherwise, does full tree layout from root
     - Clears dirty_views after layout
     - Paints all views
```

### Batching Mechanisms

The system uses **three layers of batching**:

1. **HashSet Deduplication in DispatchResult.notified**
   - Location: `presenter.rs:79`
   - Type: `HashSet<EntityId>`
   - Effect: Multiple `ctx.notify()` calls for the same view are deduplicated

2. **HashSet Deduplication in window_invalidations**
   - Location: `app.rs:611`, `mod.rs:196`
   - Type: `HashMap<WindowId, WindowInvalidation>` where `WindowInvalidation.updated: HashSet<EntityId>`
   - Effect: Multiple notifications for the same view are deduplicated again

3. **pending_flushes Counter**
   - Location: `app.rs:638`
   - Type: `usize`
   - Effect: Effects are only processed when all operations complete (counter reaches 0)

### Layout Optimization

The system also has a **layout skip optimization**:

```rust
// presenter.rs:386-390
fn layout(&mut self, window_size: Vector2F, app: &AppContext) {
    // Optimization: skip layout if no views are dirty
    if self.dirty_views.is_empty() {
        return;
    }
    // ... full tree layout ...
}
```

This means:
- If no views are dirty, layout is skipped entirely
- If ANY view is dirty, the ENTIRE tree is re-laid out (not just dirty views)

## Key Findings

### 1. Multiple notify() Calls Are Batched ✓

**Scenario**: An event handler calls `ctx.notify()` 5 times on the same view.

**Result**: 
- All 5 calls add the view_id to `DispatchResult.notified` HashSet
- HashSet deduplicates, so only 1 entry exists
- `notify_view_observers()` is called once
- View is added to `window_invalidations` once
- Layout is triggered once on the next frame

**Conclusion**: Working as intended.

### 2. Every Frame Does NOT Trigger Re-layout ✓

**Scenario**: No views call `ctx.notify()` during event handling.

**Result**:
- `DispatchResult.notified` is empty
- `window_invalidations[window_id].updated` is empty
- `dirty_views` is empty after `presenter.invalidate()`
- `presenter.build_scene()` checks `dirty_views.is_empty()` and SKIPS layout
- Only paint() runs (which is necessary to render the scene)

**Conclusion**: Working as intended.

### 3. build_scene Loop Can Iterate Multiple Times

**Scenario**: A synthetic mouse event triggers new notifications.

**Result**:
- `build_scene()` has a loop that can iterate up to 3 times (app.rs:2714)
- Purpose: Handle hover state changes after layout
- Each iteration:
  1. Takes new invalidations
  2. Calls `presenter.invalidate()` to populate `dirty_views`
  3. Calls `presenter.build_scene()` which does layout (if dirty)
  4. Synthesizes a mouse event
  5. If the event creates new invalidations, loop continues

**Impact**: This can cause multiple layouts per frame, but it's intentional and necessary for correct hover behavior.

**Conclusion**: Working as intended, but could be a performance concern if synthetic events frequently trigger new invalidations.

## Potential Optimizations

### 1. Partial Tree Layout (High Effort, High Impact)

**Current**: Any dirty view triggers a full tree layout from root.

**Proposed**: Only layout dirty subtrees.

**Implementation**:
- Track which subtrees are dirty
- During layout, skip clean subtrees (use cached positions)
- Only re-layout dirty paths

**Complexity**: High - requires careful cache invalidation and position tracking.

**Impact**: Could significantly reduce layout time for large trees with few changes.

### 2. Dirty View Rendering Optimization (Medium Effort, Medium Impact)

**Current**: `presenter.invalidate()` calls `app.render_view()` for each dirty view.

**Proposed**: Batch render_view calls or defer to layout time.

**Implementation**:
- Collect all dirty views first
- Render them in a single batch
- Or render lazily during layout

**Complexity**: Medium - requires understanding of render_view dependencies.

**Impact**: May reduce overhead from multiple render_view calls.

### 3. Reduce Synthetic Mouse Event Iterations (Low Effort, Low Impact)

**Current**: build_scene loop can iterate up to 3 times.

**Proposed**: Track if synthetic mouse event actually changed hover state, only iterate if it did.

**Implementation**:
- Before synthesizing mouse event, record current hover state
- After dispatching, check if hover state changed
- Only iterate if hover state changed

**Complexity**: Low - straightforward state comparison.

**Impact**: May reduce unnecessary iterations in some cases.

## Conclusion

The notification batching system is **already correctly implemented** and working as intended. Multiple `ctx.notify()` calls within a single event handler result in only ONE re-layout.

The main optimization opportunity is **partial tree layout** - currently any dirty view triggers a full tree layout. This is a significant undertaking but could provide substantial performance improvements for large view trees.

## Code References

- Notification batching: `app.rs:3569-3571`, `app.rs:3774-3780`
- Effect flushing: `app.rs:3115-3155`
- Layout skip optimization: `presenter.rs:386-390`
- build_scene loop: `app.rs:2714-2766`
- Window invalidation: `app.rs:3157-3171`
