use super::BoundAcquireError;

pub(super) fn new_window<T: Copy>(
    baseline: &[T],
    current: &[(T, bool)],
    equal: impl Fn(T, T) -> bool,
) -> Result<Option<T>, BoundAcquireError> {
    let mut selected = None;
    for &(element, standard) in current {
        if !standard || baseline.iter().any(|&old| equal(old, element)) {
            continue;
        }
        match selected {
            Some(previous) if !equal(previous, element) => {
                return Err(BoundAcquireError::UncertainAttribution);
            }
            Some(_) => (),
            None => selected = Some(element),
        }
    }
    Ok(selected)
}

pub(super) fn retained_window<T: Copy>(
    selected: T,
    current: &[(T, bool)],
    equal: impl Fn(T, T) -> bool,
) -> Result<(), BoundAcquireError> {
    let mut present = false;
    for &(element, standard) in current {
        if equal(selected, element) {
            if !standard {
                return Err(BoundAcquireError::UncertainAttribution);
            }
            present = true;
        }
    }
    if present {
        Ok(())
    } else {
        Err(BoundAcquireError::TargetMissing)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_window_ignores_existing_windows_and_dialogs() {
        assert_eq!(
            new_window(&[1, 2], &[(1, true), (2, true), (3, false)], |a, b| a == b),
            Ok(None)
        );
        assert_eq!(
            new_window(
                &[1, 2],
                &[(1, true), (2, false), (3, true), (4, false)],
                |a, b| a == b
            ),
            Ok(Some(3))
        );
        // A baseline dialog changing role is still an existing element.
        assert_eq!(new_window(&[1, 2], &[(2, true)], |a, b| a == b), Ok(None));
    }

    #[test]
    fn aliases_are_one_new_window_but_distinct_elements_are_ambiguous() {
        let aliases = |a: u8, b: u8| a / 10 == b / 10;
        assert_eq!(
            new_window(&[10], &[(20, true), (21, true)], aliases),
            Ok(Some(20))
        );
        assert_eq!(
            new_window(&[10], &[(20, true), (30, true)], aliases),
            Err(BoundAcquireError::UncertainAttribution)
        );
        assert_eq!(
            new_window(&[10], &[(30, true), (20, true), (21, true)], aliases),
            Err(BoundAcquireError::UncertainAttribution)
        );
    }

    #[test]
    fn retained_identity_survives_reordering_but_not_removal_or_role_change() {
        let equal = |a, b| a == b;
        assert_eq!(
            retained_window(2, &[(3, true), (2, true), (1, true), (2, true)], equal),
            Ok(())
        );
        assert_eq!(
            retained_window(2, &[(3, true), (1, true)], equal),
            Err(BoundAcquireError::TargetMissing)
        );
        assert_eq!(
            retained_window(2, &[(2, false)], equal),
            Err(BoundAcquireError::UncertainAttribution)
        );
        // Identical app-defined identifiers do not participate in object equality.
        let windows = [(3, "reused-identifier"), (4, "reused-identifier")];
        let metadata: Vec<_> = windows.iter().map(|(id, _)| (*id, true)).collect();
        assert_eq!(
            retained_window(2, &metadata, equal),
            Err(BoundAcquireError::TargetMissing)
        );
        assert_eq!(retained_window(3, &metadata, equal), Ok(()));
    }
}
