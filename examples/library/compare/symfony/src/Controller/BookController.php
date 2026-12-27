<?php

namespace App\Controller;

use App\Dto\NewBook;
use App\Entity\Book;
use App\Repository\BookRepository;
use Doctrine\ORM\EntityManagerInterface;
use Symfony\Bridge\Doctrine\Attribute\MapEntity;
use Symfony\Bundle\FrameworkBundle\Controller\AbstractController;
use Symfony\Component\HttpFoundation\JsonResponse;
use Symfony\Component\HttpKernel\Attribute\MapQueryParameter;
use Symfony\Component\HttpKernel\Attribute\MapRequestPayload;
use Symfony\Component\Routing\Attribute\Route;
use Symfony\Component\Security\Http\Attribute\IsGranted;

#[Route('/books', format: 'json')]
class BookController extends AbstractController
{
    public function __construct(private BookRepository $books)
    {
    }

    #[Route('', methods: 'GET')]
    public function list(
        #[MapQueryParameter] string $author,
        #[MapQueryParameter] int $page = 0,
    ): JsonResponse {
        return $this->json($this->books->byAuthor($author, $page));
    }

    #[Route('/{id}', methods: 'GET')]
    public function find(#[MapEntity] Book $book): JsonResponse
    {
        return $this->json($book);
    }

    #[Route('', methods: 'POST')]
    #[IsGranted('ROLE_LIBRARIAN')]
    public function add(
        #[MapRequestPayload] NewBook $new,
        EntityManagerInterface $entities,
    ): JsonResponse {
        $book = new Book($new->title, $new->author);
        $entities->persist($book);
        $entities->flush();

        return $this->json($book, 201);
    }
}
