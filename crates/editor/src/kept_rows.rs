use slint::{Model as _, ModelRc, VecModel};

pub fn keep_rows<T: Clone + PartialEq + 'static>(shown: &ModelRc<T>, next: Vec<T>) -> ModelRc<T> {
    let Some(rows) = shown.as_any().downcast_ref::<VecModel<T>>() else {
        return ModelRc::new(VecModel::from(next));
    };
    for (index, row) in next.iter().take(rows.row_count()).enumerate() {
        if rows.row_data(index).as_ref() != Some(row) {
            rows.set_row_data(index, row.clone());
        }
    }
    while rows.row_count() > next.len() {
        rows.remove(rows.row_count() - 1);
    }
    rows.extend(next.into_iter().skip(rows.row_count()));
    shown.clone()
}
