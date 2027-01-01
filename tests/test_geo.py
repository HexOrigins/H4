from datetime import UTC, datetime, timedelta

import pytest
from pydantic import ValidationError

from h4.geo.index import cell_for, neighboring_cells
from h4.geo.models import Coordinates, LocationUpdate, Product
from h4.location.store import MemoryLocationStore


def test_cells_and_neighbors():
    origin = Coordinates(lat=26.1224, lng=-80.1373)
    cell = cell_for(origin)
    assert len(cell) > 5
    assert cell in neighboring_cells(cell)
    assert len(neighboring_cells(cell)) == 7


def test_reject_bad_coordinates():
    with pytest.raises(ValidationError):
        Coordinates(lat=120, lng=0)


@pytest.mark.asyncio
async def test_product_isolation_and_stale_updates():
    store = MemoryLocationStore(ttl_seconds=30)
    now = datetime.now(UTC)
    pos = Coordinates(lat=26.1224, lng=-80.1373)
    for product in (Product.RECON, Product.BHIVE):
        assert await store.update(LocationUpdate(product=product, provider_id="same-id",
            position=pos, observed_at=now, accuracy_m=10))
    result = await store.nearby(Product.RECON, pos, radius_km=1, now=now)
    assert len(result) == 1 and result[0].product == Product.RECON
    assert not await store.update(LocationUpdate(product=Product.RECON, provider_id="same-id",
        position=pos, observed_at=now-timedelta(seconds=1), accuracy_m=10))
    assert await store.nearby(Product.RECON, pos, radius_km=1,
                              now=now+timedelta(seconds=31)) == []
