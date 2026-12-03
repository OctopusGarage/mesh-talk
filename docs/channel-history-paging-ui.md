# Group history paging

Opening group history requests one recent page from a remote peer. To load an
older page, the user requests it explicitly. The client passes the opaque cursor
from the previous response.

Users can retry a request in the preparing, blocked, offline or reset state.
The client skips automatic retries for unsupported peers. Closing the dialog or
switching scope discards pending results from the previous view.

The dialog displays up to 500 local messages, even when more remote pages are
available. Account history uses only local data.
