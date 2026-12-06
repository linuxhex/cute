# View Notification Batching - Final Report

## Summary

**The notification batching system is already correctly implemented and working as intended.** Multiple `ctx.notify()` calls within a single event handler result in only ONE re-layout, not multiple re-layouts.

## Investigation Results

### Question 1: Are multiple notify() calls batched?

**Answer: YES** ✓

The system uses multiple layers of batching:

1. **EventContext.notified HashSet** (`presenter.rs:79`)
   - Type: `HashSet<EntityId>`
   - Multiple `ctx.notify()` calls in same event handler are deduplicated

2. **window_invalidations.updated HashSet** (`app.rs:611`, `mod.rs:196`)
   - Type: `HashMap<WindowId, WindowInvalidation>` where `updated: HashSet<EntityId>`
   - Notifications from both event handling and model observation paths are deduplicated

3. **pending_flushes counter** (`app.rs:638`)
   - Ensures effects are only processed when all operations complete
   - Pattern: `pending_flushes += 1; ... flush_effects();`

### Question 2: Does every frame trigger a re-layout?

**Answer: NO** ✓

The system has a layout skip optimization:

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

When no views call `ctx.notify()`:
- `dirty_views` remains empty
- Layout is skipped entirely
- Only paint() runs (necessary to render the scene)

### Question 3: What causes multiple re-layouts per frame?

**Answer: The build_scene loop** (intentional)

The `build_scene()` method has a loop that can iterate up to 3 times (`app.rs:2714`):

```rust
for iter in 1..=3 {
    // Take invalidations
    // Invalidate views (populate dirty_views)
    // Build scene (layout + paint)
    // Synthesize MouseMoved event
    // If event creates new invalidations, loop continues
}
```

**Purpose**: Handle hover state changes after layout
**Impact**: Can cause multiple layouts per frame if synthetic mouse events trigger new notifications
**Status**: Intentional and necessary for correct hover behavior

## Code Flow Analysis

### Event Handling Path

```
Event arrives
  ↓
presenter.dispatch_event() creates EventContext
  ↓
View calls ctx.notify() (possibly multiple times)
  ↓
EventContext.notified HashSet deduplicates
  ↓
Returns DispatchResult { notified: HashSet }
  ↓
handle_non_keybound_event() processes result
  ↓
For each view_id in notified:
  notify_view_observers() adds to window_invalidations
  ↓
Actions dispatched (each increments pending_flushes)
  ↓
flush_effects() processes when pending_flushes == 0
  ↓
update_windows() calls invalidation callbacks
  ↓
window.request_redraw() schedules next frame
  ↓
Next frame: build_scene() runs
  ↓
presenter.invalidate() populates dirty_views
  ↓
if dirty_views.is_empty() → SKIP LAYOUT
else → full tree layout
```

### Model Observation Path

```
Model changes
  ↓
emit_event() invokes observation callbacks
  ↓
Callback receives ViewContext
  ↓
View calls ctx.notify()
  ↓
Pushes Effect::ViewNotification to pending_effects
  ↓
flush_effects() processes effects
  ↓
notify_view_observers() adds to window_invalidations
  ↓
(same as event handling path from here)
```

## Potential Optimizations

### 1. Partial Tree Layout (High Effort, High Impact)

**Current**: Any dirty view triggers full tree layout from root

**Proposed**: Only layout dirty subtrees

**Implementation**:
- Track which subtrees are dirty
- During layout, skip clean subtrees (use cached positions)
- Only re-layout dirty paths

**Complexity**: High - requires careful cache invalidation
**Impact**: Could significantly reduce layout time for large trees

### 2. Reduce Synthetic Mouse Iterations (Low Effort, Low Impact)

**Current**: build_scene loop can iterate up to 3 times

**Proposed**: Only iterate if hover state actually changed

**Implementation**:
- Record hover state before synthesizing mouse event
- Check if hover state changed after dispatch
- Only continue loop if hover changed

**Complexity**: Low - straightforward state comparison
**Impact**: May reduce unnecessary iterations

## Verification

### Checked for Bypass Issues

1. **Direct build_scene() calls**: None found outside normal rendering path
2. **Direct request_redraw() calls**: Only in resize callback (correct) and invalidation callback (correct)
3. **pending_flushes pattern**: Always follows `+= 1; ... flush_effects();` pattern (correct)

### No Issues Found

The batching system is correctly implemented with no bypass paths.

## Conclusion

**The notification batching is working correctly.** The system ensures:

✓ Multiple `ctx.notify()` calls are batched via HashSet deduplication
✓ Layout is skipped when no views are dirty
✓ Effects are only processed when all operations complete
✓ Single `request_redraw()` call per window per batch

**The main optimization opportunity is partial tree layout**, which would avoid re-laying out the entire tree when only a few views are dirty. This is a significant undertaking but could provide substantial performance improvements.

## Files Analyzed

- `crates/panelui_core/src/core/view/context.rs` - ViewContext::notify() implementation
- `crates/panelui_core/src/presenter.rs` - EventContext::notify() and DispatchResult
- `crates/panelui_core/src/core/app.rs` - Event loop, flush_effects, build_scene
- `crates/panelui_core/src/core/mod.rs` - WindowInvalidation struct

## Documentation Created

- `NOTIFICATION_BATCHING_ANALYSIS.md` - Detailed analysis
- `NOTIFICATION_FLOW_DIAGRAM.md` - Visual flow diagrams
