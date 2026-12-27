package photos

import (
	"container/list"
	"sync"
)

// lru is a small least-recently-used cache of served photos, bounded by the
// number of entries and their total size. A thumbnail list scrolls through
// the same few dozen photos; decoding and scaling each again is the cost.
type lru struct {
	mu       sync.Mutex
	maxItems int
	maxBytes int
	bytes    int
	order    *list.List // front = most recent
	items    map[string]*list.Element
}

type lruEntry struct {
	key string
	img Image
}

func newLRU(maxItems, maxBytes int) *lru {
	return &lru{maxItems: maxItems, maxBytes: maxBytes, order: list.New(), items: make(map[string]*list.Element)}
}

func (c *lru) get(key string) (Image, bool) {
	c.mu.Lock()
	defer c.mu.Unlock()
	el, ok := c.items[key]
	if !ok {
		return Image{}, false
	}
	c.order.MoveToFront(el)
	return el.Value.(*lruEntry).img, true
}

// put stores img; one image larger than a quarter of the budget is not
// worth evicting everything else for.
func (c *lru) put(key string, img Image) {
	size := len(img.Data)
	if size > c.maxBytes/4 {
		return
	}
	c.mu.Lock()
	defer c.mu.Unlock()
	if el, ok := c.items[key]; ok {
		c.bytes -= len(el.Value.(*lruEntry).img.Data)
		el.Value.(*lruEntry).img = img
		c.bytes += size
		c.order.MoveToFront(el)
	} else {
		c.items[key] = c.order.PushFront(&lruEntry{key: key, img: img})
		c.bytes += size
	}
	for c.order.Len() > c.maxItems || c.bytes > c.maxBytes {
		el := c.order.Back()
		if el == nil {
			return
		}
		e := el.Value.(*lruEntry)
		c.order.Remove(el)
		delete(c.items, e.key)
		c.bytes -= len(e.img.Data)
	}
}

func (c *lru) len() (int, int) {
	c.mu.Lock()
	defer c.mu.Unlock()
	return c.order.Len(), c.bytes
}
