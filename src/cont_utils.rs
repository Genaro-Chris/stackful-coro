/// A type that indicates how the stream terminated.
///
/// The `onTermination` closure receives an instance of this type.
#[derive(PartialEq, Eq, Clone, Copy)]
pub enum Termination {
    /// The stream finished as a result of calling the continuation's
    ///  `finish` method.
    Finished,

    /// The stream finished as a result of cancellation.
    Cancelled,
}

/// A type that indicates the result of yielding a value to a client, by
/// way of the continuation.
///
/// The various `yield` methods of `AsyncStream.Continuation` return this
/// type to indicate the success or failure of yielding an element to the
/// continuation.
#[derive(Debug)]
pub enum YieldResult<Element> {
    /// The stream successfully enqueued the element.
    ///
    /// This value represents the successful enqueueing of an element, whether
    /// the stream buffers the element or delivers it immediately to a pending
    /// call to `next()`. The associated value `remaining` is a hint that
    /// indicates the number of remaining slots in the buffer at the time of
    /// the `yield` call.
    ///
    /// - Note: From a thread safety point of view, `remaining` is a lower bound
    ///   on the number of remaining slots. This is because a subsequent call
    ///   that uses the `remaining` value could race on the consumption of
    ///   values from the stream.
    Enqueued, // { remaining: usize },

    /// The stream didn't enqueue the element because the buffer was full.
    ///
    /// The associated element for this case is the element dropped by the stream.
    Dropped(Element),

    /// The stream didn't enqueue the element because the stream was in a
    /// terminal state.
    ///
    /// This indicates the stream terminated prior to calling `yield`, either
    /// because the stream finished normally or through cancellation.
    Terminated,
}

/// A strategy that handles exhaustion of a buffer’s capacity.
pub enum BufferingPolicy {
    /// Continue to add to the buffer, without imposing a limit on the number
    /// of buffered elements.
    Unbounded,

    /// When the buffer is full, discard the newly received element.
    ///
    /// This strategy enforces keeping at most the specified number of oldest values.
    ///
    /// - Note: If the specified number is zero or negative, no elements are buffered.
    ///   In that case, an iterator receives an element only if it is already awaiting a value when the continuation yields.
    BufferingOldest(usize),

    /// When the buffer is full, discard the oldest element in the buffer.
    ///
    /// This strategy enforces keeping at most the specified number of newest values.
    ///
    /// - Note: If the specified number is zero or negative, no elements are buffered.
    ///   In that case, an iterator receives an element only if it is already awaiting a value when the continuation yields.
    BufferingNewest(usize),
}
